/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A question that times out while the server is still loading says so.
//!
//! The server here answers `initialize` and then holds every other question, as the native
//! TypeScript server does while it loads a project.

use prod_code_engine_generic::{GenericLspConfig, GenericLspEngine};
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

const SERVER: &str = r#"
import json, sys

def send(message):
    body = json.dumps(message).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body))
    sys.stdout.buffer.write(body)
    sys.stdout.buffer.flush()

def read():
    length = 0
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        line = line.strip()
        if not line:
            break
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":")[1])
    if not length:
        return None
    return json.loads(sys.stdin.buffer.read(length))

while True:
    message = read()
    if message is None:
        break
    if message.get("method") == "initialize":
        send({"jsonrpc": "2.0", "id": message["id"], "result": {"capabilities": {}}})
"#;

fn config(script: &Path) -> GenericLspConfig {
    GenericLspConfig {
        command: "python3".to_string(),
        args: vec![script.to_string_lossy().into_owned()],
        env: HashMap::new(),
        request_timeout: Duration::from_millis(600),
        health_probe_interval: None,
        ..Default::default()
    }
}

async fn held_error(method: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("server.py");
    std::fs::write(&script, SERVER).unwrap();
    let engine = GenericLspEngine::spawn(dir.path(), config(&script))
        .await
        .expect("the server starts");
    let error = engine
        .send_request(
            method,
            serde_json::json!({
                "textDocument": { "uri": "file:///wherever/a.ts" },
                "position": { "line": 0, "character": 0 }
            }),
        )
        .await
        .expect_err("the server holds the question");
    format!("{error}")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_definition_names_loading_and_says_to_repeat() {
    let error = held_error("textDocument/definition").await;
    assert!(
        error.starts_with("Timeout waiting for response to 'textDocument/definition'"),
        "{error}"
    );
    assert!(error.contains("loading or indexing"), "{error}");
    assert!(error.contains("running for"), "{error}");
    assert!(error.contains("Repeat the call"), "{error}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_hover_keeps_the_plain_timeout_text() {
    let error = held_error("textDocument/hover").await;
    assert_eq!(
        error,
        "Timeout waiting for response to 'textDocument/hover'"
    );
}
