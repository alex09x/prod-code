/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! #2411: an answer that lists uses says which targets the index has no data for.

use super::{GenericLspEngine, ridx_config, workspace};
use prod_code_protocol::readiness::{BUSY_MEMBER, Busy};
use serde_json::json;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn uses_from_an_index_that_lacks_targets_come_with_their_names() {
    let (dir, script) = workspace();
    let index = dir.path().join("target/ridx");
    std::fs::create_dir_all(&index).unwrap();
    let manifest = |complete: bool| {
        std::fs::write(
            index.join("ridx_manifest.json"),
            json!({ "crates": [], "complete": complete }).to_string(),
        )
        .unwrap();
    };
    std::fs::write(
        index.join("reindex.log"),
        "  Not indexed    : `b` of b\n\nSuccess: Indexed workspace\n",
    )
    .unwrap();
    manifest(false);
    let mut config = ridx_config(&script, json!({ "ridx/status": 2 }));
    let root = dir.path().to_string_lossy();
    config.env.insert(
        "FAKE_RIDX_STATUS".into(),
        json!({ "roots": [{ "root": root, "indexed": true, "error": null }] }).to_string(),
    );
    let engine = GenericLspEngine::spawn(dir.path(), config).await.unwrap();
    let ask = async |method: &str| {
        let params = json!({ "query": "indexed", "textDocument": { "uri": "file:///w/a.rs" }, "position": { "line": 0, "character": 0 } });
        engine.send_request(method, params).await.unwrap()
    };
    let answer = ask("textDocument/references").await;
    let note: Busy = serde_json::from_value(answer[BUSY_MEMBER].clone()).expect("a note");
    assert_eq!(note.not_indexed.as_deref(), Some("`b` of b"), "{answer}");

    // Where a name is declared is not a list that may be short.
    let symbols = ask("workspace/symbol").await;
    assert!(symbols.get(BUSY_MEMBER).is_none(), "{symbols}");

    // Once the target compiles, the next answer is whole and says nothing.
    manifest(true);
    let whole = ask("textDocument/references").await;
    assert!(whole.get(BUSY_MEMBER).is_none(), "{whole}");
}
