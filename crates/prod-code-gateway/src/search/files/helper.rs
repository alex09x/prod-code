/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! An administrator may supply a trusted, read-only parser directory. Never load
//! its native code in the gateway, or resolve libraries from a project directory.
use super::syntax::{Parsed, parse};
use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    time::Duration,
};

struct Process {
    child: Child,
    send: Sender<(String, String)>,
    recv: Receiver<Option<Parsed>>,
}
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Process {
    fn spawn(dir: &PathBuf) -> Option<Self> {
        let exe = std::env::current_exe().ok()?;
        if exe.file_stem()? != "prod-code-server" {
            return None;
        }
        let mut child = Command::new(exe)
            .arg("--search-parser-helper")
            .current_dir(dir)
            .env("TREE_SITTER_LANGUAGE_PACK_LIBS_DIR", dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut input = child.stdin.take()?;
        let mut output = BufReader::new(child.stdout.take()?);
        let (send, requests) = mpsc::channel::<(String, String)>();
        let (answers, recv) = mpsc::channel();
        let process = Self { child, send, recv };
        // Both pipe directions must be covered by the deadline, including a stuck write.
        std::thread::Builder::new()
            .name("search-parser".into())
            .spawn(move || {
                for request in requests {
                    if serde_json::to_writer(&mut input, &request).is_err()
                        || input.write_all(b"\n").is_err()
                        || input.flush().is_err()
                    {
                        break;
                    }
                    let mut line = String::new();
                    if output.read_line(&mut line).is_err() {
                        break;
                    }
                    let Ok(answer) = serde_json::from_str(&line) else {
                        break;
                    };
                    if answers.send(answer).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(process)
    }
}

pub(super) struct Helper {
    dir: Option<PathBuf>,
    process: Option<Process>,
}
impl Helper {
    pub fn new() -> Self {
        let dir = std::env::var_os("PROD_CODE_SEARCH_GRAMMARS")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.is_dir());
        Self { dir, process: None }
    }
    pub fn request(&mut self, language: &str, text: &str) -> Option<Parsed> {
        let dir = self.dir.as_ref()?;
        if self.process.is_none() {
            self.process = Process::spawn(dir);
        }
        if let Some(p) = &self.process
            && p.send.send((language.to_owned(), text.to_owned())).is_ok()
            && let Ok(result) = p.recv.recv_timeout(Duration::from_secs(1))
        {
            return result;
        }
        // One broken scanner must not consume the entire query budget.
        self.process = None;
        self.dir = None;
        None
    }
}

#[doc(hidden)]
pub fn parser_helper() -> anyhow::Result<()> {
    let mut parser = tree_sitter::Parser::new();
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let (id, text): (String, String) = serde_json::from_str(&line?)?;
        anyhow::ensure!(
            id.len() <= 80 && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'),
            "invalid grammar ID"
        );
        let result = tree_sitter_language_pack::get_language(&id)
            .ok()
            .and_then(|lang| parse(&mut parser, &lang, &text));
        serde_json::to_writer(&mut out, &result)?;
        out.write_all(b"\n")?;
        out.flush()?;
    }
    Ok(())
}
