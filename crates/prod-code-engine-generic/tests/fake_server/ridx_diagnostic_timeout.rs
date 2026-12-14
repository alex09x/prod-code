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
    config.env.insert(
        "FAKE_RIDX_STATUS".into(),
        json!({"roots":[{"root":"/w","indexed":true,"building":true}]}).to_string(),
    );
    let engine = GenericLspEngine::spawn(dir.path(), config).await.unwrap();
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
        "being rebuilt",
        "prod-code status",
        "Timeout waiting for response",
    ] {
        assert!(message.contains(part), "{message}");
    }
}
