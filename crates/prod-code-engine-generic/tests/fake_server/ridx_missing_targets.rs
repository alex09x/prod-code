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
    let engine = async |missing: serde_json::Value| {
        let mut config = ridx_config(&script, json!({ "ridx/status": 2 }));
        let root = json!({ "root": "/w", "indexed": true, "error": null, "notIndexed": missing });
        config.env.insert(
            "FAKE_RIDX_STATUS".into(),
            json!({ "roots": [root] }).to_string(),
        );
        GenericLspEngine::spawn(dir.path(), config).await.unwrap()
    };
    let ask = async |engine: &GenericLspEngine, method: &str| {
        let params = json!({ "query": "indexed", "textDocument": { "uri": "file:///w/a.rs" }, "position": { "line": 0, "character": 0 } });
        engine.send_request(method, params).await.unwrap()
    };
    let behind_a = json!([{ "package": "b", "target": "b", "kind": "lib", "tests": true, "reason": "dependency", "needs": ["a"] }]);
    let lacking = engine(behind_a).await;
    let answer = ask(&lacking, "textDocument/references").await;
    let note: Busy = serde_json::from_value(answer[BUSY_MEMBER].clone()).expect("a note");
    let said = note.not_indexed.expect("the targets");
    assert_eq!(
        said.targets,
        "the unit tests of `b` of b (a does not compile)"
    );

    // Where a name is declared is not a list that may be short.
    let symbols = ask(&lacking, "workspace/symbol").await;
    assert!(symbols.get(BUSY_MEMBER).is_none(), "{symbols}");

    let whole = engine(json!([])).await;
    let answer = ask(&whole, "textDocument/references").await;
    assert!(answer.get(BUSY_MEMBER).is_none(), "{answer}");
}
