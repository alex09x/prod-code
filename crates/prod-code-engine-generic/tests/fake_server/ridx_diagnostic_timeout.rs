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
