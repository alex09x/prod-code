/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::{Gateway, text_of, tool};
use serde_json::json;
use std::fs;

#[tokio::test]
async fn file_search_tracks_a_synced_workspace_without_a_language_server() {
    let gateway = Gateway::start();
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("src");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("worker.py");
    fs::write(&path, "def run():\n    print('coalescing backlog')\n").unwrap();
    let ask = |q: &str| {
        tool(
            gateway.addr,
            root.path(),
            "code_search",
            json!({"query":q,"files":true,"path":"src","limit":4}),
        )
    };
    let first = text_of(&ask("coalescing backlog").await);
    assert!(first.contains("src/worker.py:2"), "{first}");
    fs::write(&path, "def run():\n    print('scheduler ticking')\n").unwrap();
    let second = text_of(&ask("scheduler ticking").await);
    assert!(second.contains("src/worker.py:2"), "{second}");
    let stale = text_of(&ask("coalescing backlog").await);
    assert!(stale.contains("0 matching file(s)"), "{stale}");
    fs::remove_file(path).unwrap();
    let deleted = text_of(&ask("scheduler ticking").await);
    assert!(deleted.contains("0 matching file(s)"), "{deleted}");
}
