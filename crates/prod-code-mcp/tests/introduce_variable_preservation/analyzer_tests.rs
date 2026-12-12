/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The harness must fail with a name, not hang, when its analyzer never answers. The children
//! here are shell scripts standing in for rust-analyzer.

use super::{Analyzer, Deadlines};
use serde_json::json;
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

/// A silent child would otherwise hold the test for an hour.
const SILENT: &str = "exec sleep 3600";

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    let file = dir.path().join("src/main.rs");
    std::fs::write(&file, "fn main() {}\n").unwrap();
    (dir, file)
}

fn fake(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    command
}

fn framed(body: &str) -> String {
    format!(
        "printf 'Content-Length: {}\\r\\n\\r\\n%s' '{body}';",
        body.len()
    )
}

fn message(payload: Box<dyn std::any::Any + Send>) -> String {
    match payload.downcast::<String>() {
        Ok(text) => *text,
        Err(other) => other
            .downcast_ref::<&str>()
            .map_or_else(|| "non-text panic".to_string(), |text| (*text).to_string()),
    }
}

fn assert_gone(pid_file: &Path) {
    let pid = std::fs::read_to_string(pid_file).expect("the fake child wrote its pid");
    let alive = Command::new("kill")
        .args(["-0", pid.trim()])
        .output()
        .unwrap()
        .status
        .success();
    assert!(!alive, "analyzer child {} outlived the harness", pid.trim());
}

fn quick(start_ms: u64) -> Deadlines {
    Deadlines {
        start: Duration::from_millis(start_ms),
        request: Duration::from_millis(300),
    }
}

#[test]
fn a_child_that_never_answers_fails_startup_naming_the_phase() {
    let (dir, file) = fixture();
    let pid = dir.path().join("pid");
    let script = format!("echo $$ > '{}'; {SILENT}", pid.display());
    let began = Instant::now();
    let failed = catch_unwind(AssertUnwindSafe(|| {
        Analyzer::start_with(fake(&script), &file, "fn main() {}\n", quick(300));
    }));
    let text = message(failed.expect_err("startup must not succeed"));
    assert!(
        began.elapsed() < Duration::from_secs(30),
        "took {:?}",
        began.elapsed()
    );
    assert!(
        text.contains("stalled") && text.contains("`initialize`"),
        "{text}"
    );
    assert_gone(&pid);
}

#[test]
fn a_child_that_goes_quiet_after_startup_fails_the_request_naming_the_method() {
    let (dir, file) = fixture();
    let pid = dir.path().join("pid");
    let initialized = framed(&json!({"jsonrpc":"2.0", "id":1, "result":{}}).to_string());
    let status = framed(
        &json!({"jsonrpc":"2.0", "method":"experimental/serverStatus",
            "params":{"quiescent":true}})
        .to_string(),
    );
    let script = format!(
        "{initialized} {status} echo $$ > '{}'; {SILENT}",
        pid.display()
    );
    let mut analyzer = Analyzer::start_with(fake(&script), &file, "fn main() {}\n", quick(30_000));
    let began = Instant::now();
    let failed = catch_unwind(AssertUnwindSafe(|| {
        analyzer.request("textDocument/hover", json!({}));
    }));
    let text = message(failed.expect_err("a silent child must not answer"));
    assert!(
        began.elapsed() < Duration::from_secs(30),
        "took {:?}",
        began.elapsed()
    );
    assert!(
        text.contains("stalled") && text.contains("`textDocument/hover`"),
        "{text}"
    );
    drop(analyzer);
    assert_gone(&pid);
}

#[test]
fn a_child_that_stops_reading_its_input_cannot_block_startup_in_a_write() {
    let (dir, file) = fixture();
    let pid = dir.path().join("pid");
    let initialized = framed(&json!({"jsonrpc":"2.0", "id":1, "result":{}}).to_string());
    // Answers `initialize`, then never reads again; the opened document is far larger than a
    // pipe buffer, so a synchronous write of it would block for good.
    let script = format!("{initialized} echo $$ > '{}'; {SILENT}", pid.display());
    let source = "x".repeat(4 * 1024 * 1024);
    let began = Instant::now();
    let failed = catch_unwind(AssertUnwindSafe(|| {
        Analyzer::start_with(fake(&script), &file, &source, quick(1_000));
    }));
    let text = message(failed.expect_err("startup must not succeed"));
    assert!(
        began.elapsed() < Duration::from_secs(30),
        "took {:?}",
        began.elapsed()
    );
    assert!(
        text.contains("stalled") && text.contains("initial indexing"),
        "{text}"
    );
    assert_gone(&pid);
}

#[test]
fn a_child_that_never_stops_talking_still_hits_the_startup_deadline() {
    let (dir, file) = fixture();
    let pid = dir.path().join("pid");
    let initialized = framed(&json!({"jsonrpc":"2.0", "id":1, "result":{}}).to_string());
    let noise = framed(&json!({"jsonrpc":"2.0", "method":"$/progress", "params":{}}).to_string());
    let script = format!(
        "echo $$ > '{}'; {initialized} while :; do {noise} done",
        pid.display()
    );
    let began = Instant::now();
    let failed = catch_unwind(AssertUnwindSafe(|| {
        Analyzer::start_with(fake(&script), &file, "fn main() {}\n", quick(1_000));
    }));
    let text = message(failed.expect_err("noise is not a quiescent status"));
    assert!(
        began.elapsed() < Duration::from_secs(30),
        "took {:?}",
        began.elapsed()
    );
    assert!(
        text.contains("stalled") && text.contains("initial indexing"),
        "{text}"
    );
    assert_gone(&pid);
}

#[test]
fn a_child_that_exits_is_reported_as_exited() {
    let (_dir, file) = fixture();
    let failed = catch_unwind(AssertUnwindSafe(|| {
        Analyzer::start_with(fake("exit 0"), &file, "fn main() {}\n", quick(30_000));
    }));
    let text = message(failed.expect_err("an exited child cannot start"));
    assert!(text.contains("analyzer exited"), "{text}");
}
