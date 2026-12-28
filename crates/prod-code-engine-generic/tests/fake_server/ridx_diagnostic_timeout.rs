/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::{Duration, GenericLspEngine, open_late_clean, ridx_config, workspace};
use serde_json::json;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn silent_rust_pull_reports_the_requested_version_and_current_index_state() {
    let (dir, script) = workspace();
    let uri = format!("file://{}/a.rs", dir.path().display());
    let mut config = ridx_config(
        &script,
        json!({"ridx/status": 2, "textDocument/diagnostic": 1}),
    );
    config.request_timeout = Duration::from_millis(750);
    config.env.insert("FAKE_SILENT_PULL".into(), "1".into());
    for (root, state) in [
        (json!({"building": true}), "being rebuilt"),
        (
            json!({"building": false, "sessionIndex": {"building": true}}),
            "still checking the package",
        ),
    ] {
        let mut root = root;
        root["root"] = "/w".into();
        root["indexed"] = true.into();
        config.env.insert(
            "FAKE_RIDX_STATUS".into(),
            json!({ "roots": [root] }).to_string(),
        );
        let engine = GenericLspEngine::spawn(dir.path(), config.clone())
            .await
            .unwrap();
        open_late_clean(&engine, &uri).await;
        let error = tokio::time::timeout(Duration::from_secs(4), engine.ridx_diagnostics(&uri))
            .await
            .expect("bounded status probe")
            .expect("versioned Rust diagnostics")
            .expect_err("a provisional empty publication must not pass validation");
        let message = format!("{error:#}");
        for part in [
            "compiler diagnostics",
            "document version 1",
            state,
            "Timeout waiting for response",
        ] {
            assert!(message.contains(part), "{message}");
        }
    }
}

/// ridx answers a pull itself when the time it was given is over; that reads the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pull_ridx_gave_up_on_is_reported_as_out_of_time() {
    let (dir, script) = workspace();
    let uri = format!("file://{}/a.rs", dir.path().display());
    let mut config = ridx_config(
        &script,
        json!({"ridx/status": 2, "textDocument/diagnostic": 1}),
    );
    config.env.insert(
        "FAKE_RESPONSE".into(),
        json!({"error": {"code": -32803, "message": "not known yet",
            "data": {"reason": "timeout", "coveredVersion": null}}})
        .to_string(),
    );
    let engine = GenericLspEngine::spawn(dir.path(), config).await.unwrap();
    open_late_clean(&engine, &uri).await;
    let error = engine
        .ridx_diagnostics_within(&uri, Duration::from_secs(90))
        .await
        .expect("versioned Rust diagnostics")
        .expect_err("no diagnostics");
    let message = format!("{error:#}");
    assert!(message.contains("ridx had none after 90 s"), "{message}");
    assert!(message.contains("No validation result"), "{message}");
}

/// The library does not compile, so the compiler never gets to the test. The answer took as long as
/// the caller had, 110 seconds for a move.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_target_behind_a_broken_crate_is_not_waited_for() {
    let (dir, script) = workspace();
    std::fs::create_dir(dir.path().join("tests")).unwrap();
    let manifest = "[package]\nname = \"shop\"\n";
    std::fs::write(dir.path().join("Cargo.toml"), manifest).unwrap();
    let mut config = ridx_config(
        &script,
        json!({"ridx/status": 2, "textDocument/diagnostic": 1}),
    );
    config.env.insert("FAKE_SILENT_PULL".into(), "1".into());
    let missing = json!([{ "package": "shop", "target": "t", "kind": "test", "tests": false,
        "reason": "dependency", "needs": ["shop"] }]);
    let root = json!({ "root": "/w", "indexed": true, "building": false, "notIndexed": missing });
    let status = json!({ "roots": [root] });
    config
        .env
        .insert("FAKE_RIDX_STATUS".into(), status.to_string());
    let engine = GenericLspEngine::spawn(dir.path(), config).await.unwrap();
    let ask = async |file: &str, wait: u64| {
        let root = dir.path().canonicalize().unwrap();
        let uri = format!("file://{}/{file}", root.display());
        open_late_clean(&engine, &uri).await;
        let answer = engine.ridx_diagnostics_within(&uri, Duration::from_secs(wait));
        let error = answer.await.expect("versioned Rust diagnostics");
        format!("{:#}", error.expect_err("no diagnostics"))
    };
    let of_test = tokio::time::timeout(Duration::from_secs(20), ask("tests/t.rs", 90));
    let of_test = of_test.await.expect("an answer long before that time");
    let why = "no data for the test `t` of shop (shop does not compile), and the compiler does not";
    assert!(of_test.contains(why), "{of_test}");
    // The library itself is compiled, and yet has no answer while the test is open.
    let of_library = tokio::time::timeout(Duration::from_secs(20), ask("src/a.rs", 90));
    let of_library = of_library.await.expect("an answer long before that time");
    let why = "the compiler does not get to tests/t.rs; no text has an answer while that is open";
    assert!(of_library.contains(why), "{of_library}");
    let root = dir.path().canonicalize().unwrap();
    let closed =
        json!({ "textDocument": { "uri": format!("file://{}/tests/t.rs", root.display()) } });
    engine
        .send_notification("textDocument/didClose", closed)
        .await
        .unwrap();
    let of_library = ask("src/a.rs", 4).await;
    assert!(of_library.contains("Timeout waiting"), "{of_library}");
}

/// ridx 0.6.1 says so itself, and at once. The check of a refactoring goes by these words: the file is
/// named as not checked, and the change is not refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pull_for_a_target_without_an_index_is_told_with_the_target() {
    let (dir, script) = workspace();
    let uri = format!("file://{}/a.rs", dir.path().display());
    let methods = json!({"ridx/status": 2, "textDocument/diagnostic": 1});
    let mut config = ridx_config(&script, methods);
    let targets = json!([{ "package": "shop", "target": "t", "kind": "test", "tests": false,
        "reason": "dependency", "needs": ["shop"] }]);
    let refused = json!({ "error": { "code": -32803, "message": "no diagnostics", "data": {
        "reason": "diagnosticsUnavailable", "detail": "notIndexed", "version": 1,
        "targets": targets } } });
    config
        .env
        .insert("FAKE_RESPONSE".into(), refused.to_string());
    let engine = GenericLspEngine::spawn(dir.path(), config).await.unwrap();
    open_late_clean(&engine, &uri).await;
    let answer = engine
        .ridx_diagnostics_within(&uri, Duration::from_secs(90))
        .await;
    let error = answer.expect("versioned Rust diagnostics");
    let error = format!("{:#}", error.expect_err("no diagnostics"));
    let why = "the index has no data for the test `t` of shop (shop does not compile), and the \
               compiler does not get to this file";
    assert!(error.ends_with(why), "{error}");
}
