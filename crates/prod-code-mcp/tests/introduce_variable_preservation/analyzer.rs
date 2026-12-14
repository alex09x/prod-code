/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A real analyzer child, killed and joined on drop. Diagnostics are deliberately not the
//! correctness oracle: the programs are separately compiled and executed by the preservation
//! harness.
//!
//! Every wait on the child has a deadline. A reader thread frames the child's output and hands
//! messages over a channel, and a writer thread owns the child's input, so the waiting side only
//! queues bytes and uses a timed receive: it cannot block past the deadline however the child
//! behaves, even one that stops reading its input or never stops talking. An expired deadline
//! panics and names the stalled phase or request method.

use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// How long the harness waits on the child. Generous for a cold hosted runner (a whole run of
/// this test binary takes about a minute, one analyzer start a few seconds) and far below the
/// job limit, so a stall fails with a name instead of holding the job until it is cancelled.
#[derive(Clone, Copy, Debug)]
pub struct Deadlines {
    /// `initialize` plus the first quiescent status, measured together from the spawn.
    pub start: Duration,
    /// One request, from sending it to its answer.
    pub request: Duration,
}

impl Default for Deadlines {
    fn default() -> Self {
        Self {
            start: Duration::from_secs(180),
            request: Duration::from_secs(90),
        }
    }
}

enum Incoming {
    Message(Value),
    Closed(String),
}

pub struct Analyzer {
    child: Child,
    /// Bytes for the writer thread; dropped first on drop so that thread ends.
    input: Option<Sender<Vec<u8>>>,
    writer: Option<JoinHandle<()>>,
    incoming: Receiver<Incoming>,
    reader: Option<JoinHandle<()>>,
    deadlines: Deadlines,
    id: u32,
}

impl Analyzer {
    pub fn start(file: &Path, source: &str) -> Self {
        let mut program = Command::new("ridx");
        program.arg("lsp").env("RIDX_NO_BUILD_SCRIPTS", "1");
        Self::start_with(program, file, source, Deadlines::default())
    }

    /// Starts `program` as the analyzer. Any panic below drops the half-built value, which
    /// kills and joins the child.
    pub fn start_with(
        mut program: Command,
        file: &Path,
        source: &str,
        deadlines: Deadlines,
    ) -> Self {
        let began = Instant::now();
        let mut child = program
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start ridx lsp");
        let stdin = child.stdin.take().unwrap();
        let (input, queued) = channel();
        let writer = std::thread::spawn(move || write_all(stdin, queued));
        let output = BufReader::new(child.stdout.take().unwrap());
        let (outgoing, incoming) = channel();
        let reader = std::thread::spawn(move || read_all(output, outgoing));
        let mut analyzer = Self {
            child,
            input: Some(input),
            writer: Some(writer),
            incoming,
            reader: Some(reader),
            deadlines,
            id: 0,
        };
        let deadline = began + deadlines.start;
        let root = file.parent().unwrap().parent().unwrap();
        let root_uri = url::Url::from_file_path(root).unwrap().to_string();
        let initialized = analyzer.request_by(
            "initialize",
            json!({
            "processId": std::process::id(), "rootUri": root_uri,
            "workspaceFolders": [{"uri":root_uri,"name":"preservation_fixture"}],
            "capabilities": {"textDocument":{"hover":{"contentFormat":["markdown"]}}},
            "initializationOptions": {"buildScripts":false}
            }),
            deadline,
            "startup phase `initialize`",
        );
        analyzer.send(json!({"jsonrpc":"2.0", "method":"initialized", "params":{}}));
        analyzer.send(
            json!({"jsonrpc":"2.0", "method":"textDocument/didOpen", "params":{
                "textDocument": {"uri": url::Url::from_file_path(file).unwrap().as_str(),
                    "languageId":"rust", "version":1, "text":source}
            }}),
        );
        if initialized
            .pointer("/capabilities/experimental/ridx")
            .is_some()
        {
            loop {
                let status = analyzer.request_by(
                    "ridx/status",
                    json!({}),
                    deadline,
                    "startup phase `initial indexing`",
                );
                if let Some(roots) = status["roots"].as_array()
                    && !roots.is_empty()
                    && roots.iter().all(|r| {
                        r["indexed"] == true && r["building"] != true && r["pendingChanges"] != true
                    })
                {
                    return analyzer;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        // The scripted children in the deadline tests signal readiness explicitly.
        loop {
            let value = analyzer.receive(
                deadline,
                "startup phase `initial indexing` (the quiescent status)",
            );
            if value["method"] == "experimental/serverStatus"
                && value["params"]["quiescent"] == true
            {
                break;
            }
            analyzer.answer_server_request(&value);
        }
        analyzer
    }

    fn send(&mut self, value: Value) {
        let text = value.to_string();
        let frame = format!("Content-Length: {}\r\n\r\n{}", text.len(), text).into_bytes();
        // Queueing never blocks. The writer thread ends when a write fails, so a failed queue
        // means the child closed its input.
        let queued = self.input.as_ref().is_some_and(|tx| tx.send(frame).is_ok());
        assert!(queued, "analyzer exited: cannot write to it");
    }

    /// The next message, or a panic naming `what` when the deadline passes or the child is gone.
    fn receive(&mut self, deadline: Instant, what: &str) -> Value {
        // Checked before every receive: a timed receive still returns queued messages, so a
        // child that never stops talking would otherwise outlive its deadline.
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(
            !left.is_zero(),
            "analyzer stalled: no answer in {what} before its deadline"
        );
        match self.incoming.recv_timeout(left) {
            Ok(Incoming::Message(value)) => value,
            Ok(Incoming::Closed(why)) => panic!("analyzer exited while waiting in {what}: {why}"),
            Err(RecvTimeoutError::Timeout) => {
                panic!("analyzer stalled: no answer in {what} before its deadline")
            }
            Err(RecvTimeoutError::Disconnected) => {
                panic!("analyzer exited while waiting in {what}")
            }
        }
    }

    pub fn request(&mut self, method: &str, params: Value) -> Value {
        let deadline = Instant::now() + self.deadlines.request;
        self.request_by(method, params, deadline, &format!("request `{method}`"))
    }

    fn request_by(&mut self, method: &str, params: Value, deadline: Instant, what: &str) -> Value {
        self.id += 1;
        let id = self.id;
        self.send(json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}));
        loop {
            let value = self.receive(deadline, what);
            if value.get("method").is_some() {
                self.answer_server_request(&value);
            } else if value.get("id").and_then(Value::as_u64) == Some(u64::from(id)) {
                assert!(value.get("error").is_none(), "{method}: {value}");
                return value["result"].clone();
            }
        }
    }

    fn answer_server_request(&mut self, value: &Value) {
        if let Some(id) = value.get("id") {
            let result = if value["method"] == "workspace/configuration" {
                json!(vec![
                    Value::Null;
                    value["params"]["items"].as_array().map_or(0, Vec::len)
                ])
            } else {
                Value::Null
            };
            self.send(json!({"jsonrpc":"2.0", "id":id, "result":result}));
        }
    }
}

/// Writes queued frames to the child. A child that stops reading blocks only this thread; the
/// owner kills the child on drop, which fails the write and ends the thread.
fn write_all(mut stdin: ChildStdin, queued: Receiver<Vec<u8>>) {
    while let Ok(frame) = queued.recv() {
        if stdin
            .write_all(&frame)
            .and_then(|()| stdin.flush())
            .is_err()
        {
            return;
        }
    }
}

/// Joins `thread` unless it is still running after a grace period. A grandchild that kept a pipe
/// open must not hold the test.
fn join_bounded(thread: Option<JoinHandle<()>>) {
    if let Some(thread) = thread {
        let until = Instant::now() + Duration::from_secs(2);
        while !thread.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        if thread.is_finished() {
            thread.join().ok();
        }
    }
}

/// Frames the child's output until it closes or the receiving side is gone.
fn read_all(mut output: BufReader<ChildStdout>, outgoing: Sender<Incoming>) {
    loop {
        let next = match read_message(&mut output) {
            Ok(value) => Incoming::Message(value),
            Err(why) => {
                outgoing.send(Incoming::Closed(why)).ok();
                return;
            }
        };
        if outgoing.send(next).is_err() {
            return;
        }
    }
}

fn read_message(output: &mut BufReader<ChildStdout>) -> Result<Value, String> {
    let mut len = None;
    loop {
        let mut line = String::new();
        let read = output.read_line(&mut line).map_err(|e| e.to_string())?;
        if read == 0 {
            return Err("end of output".to_string());
        }
        if line == "\r\n" {
            break;
        }
        if let Some(n) = line.strip_prefix("Content-Length:") {
            len = Some(n.trim().parse::<usize>().map_err(|e| e.to_string())?);
        }
    }
    let mut bytes = vec![0; len.ok_or("missing LSP content length")?];
    output.read_exact(&mut bytes).map_err(|e| e.to_string())?;
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

impl Drop for Analyzer {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().expect("join analyzer child");
        // The child is gone, so its pipes are closed and both threads end.
        self.input = None;
        join_bounded(self.writer.take());
        join_bounded(self.reader.take());
    }
}

#[cfg(test)]
#[path = "analyzer_tests.rs"]
mod tests;
