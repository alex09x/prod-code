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

fn behind_a() -> serde_json::Value {
    json!([{ "package": "b", "target": "b", "kind": "lib", "tests": true, "reason": "dependency", "needs": ["a"] }])
}

/// ridx renames in those targets as far as it can tell: the answer names the places it left, and
/// nothing when it left none (#2415).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_names_the_places_the_server_left() {
    let (dir, script) = workspace();
    let rename = async |missing: serde_json::Value, left: Option<&str>| {
        let mut config = ridx_config(&script, json!({ "ridx/status": 2 }));
        let root = json!({ "root": "/w", "indexed": true, "error": null, "notIndexed": missing });
        let status = json!({ "roots": [root] }).to_string();
        config.env.insert("FAKE_RIDX_STATUS".into(), status);
        if let Some(left) = left {
            config.env.insert("FAKE_RENAME_LEFT".into(), left.into());
        }
        let engine = GenericLspEngine::spawn(dir.path(), config).await.unwrap();
        let params = json!({ "textDocument": { "uri": "file:///w/a.rs" }, "position": { "line": 0, "character": 0 }, "newName": "took" });
        let answer = engine
            .send_request("textDocument/rename", params)
            .await
            .unwrap();
        assert!(answer["result"]["changes"].is_object(), "{answer}");
        serde_json::from_value::<Busy>(answer[BUSY_MEMBER].clone()).ok()
    };
    let said = "Some places were not renamed. `take` may be the same there: c/src/lib.rs:3.";
    let note = rename(behind_a(), Some(said)).await.expect("a note");
    assert_eq!(note.describe(), said);
    assert!(
        note.not_indexed
            .unwrap()
            .advice("grep", "check")
            .starts_with(said)
    );
    assert_eq!(rename(behind_a(), None).await, None);
    // With a whole index the answer is not held for a warning.
    let started = std::time::Instant::now();
    assert_eq!(rename(json!([]), None).await, None);
    assert!(started.elapsed() < std::time::Duration::from_secs(4));
}

/// The places are named below the checkout, not by their path on the node (#2415).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_deletion_names_its_places_in_the_checkout() {
    let (dir, script) = workspace();
    let mut config = ridx_config(&script, json!({ "ridx/status": 2, "ridx/safeDelete": 2 }));
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let place = url::Url::from_file_path(root.join("b/src/lib.rs")).unwrap();
    let refused = json!({
        "refused": true,
        "reason": "notIndexed",
        "remainingUses": [{ "uri": place.as_str(), "range": { "start": { "line": 16, "character": 4 }, "end": { "line": 16, "character": 9 } } }],
        "targets": behind_a(),
    });
    config
        .env
        .insert("FAKE_RIDX_SAFE_DELETE".into(), refused.to_string());
    let engine = GenericLspEngine::spawn(dir.path(), config).await.unwrap();
    let params = json!({ "textDocument": { "uri": "file:///w/a.rs" }, "position": { "line": 0, "character": 0 } });
    let error = engine
        .ridx_safe_delete(&params)
        .await
        .expect("declared")
        .expect_err("refused");
    let error = format!("{error:#}");
    assert!(
        error.contains("1 place(s) with the name: b/src/lib.rs:17:5"),
        "{error}"
    );
}
