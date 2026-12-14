/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_timed_out_query_discards_its_connection_without_replaying_it() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let ws = prod_code_testkit::Workspace::new(&[("src/lib.rs", "pub fn a() {}\n")]);
    let slow = Arc::new(AtomicBool::new(false));
    let handshakes = Arc::new(AtomicUsize::new(0));
    let (delay, counted) = (Arc::clone(&slow), Arc::clone(&handshakes));
    let gateway = prod_code_testkit::ScriptedGateway::start(move |method, _| {
        if method == "prod-code/handshake" {
            counted.fetch_add(1, Ordering::SeqCst);
        }
        if method == "textDocument/documentSymbol" && delay.swap(false, Ordering::SeqCst) {
            return serde_json::json!({ "prod-code/no-response": true });
        }
        serde_json::json!([])
    })
    .await;
    let root = ws.root();
    let file = ws.path("src/lib.rs");
    pooled_query(
        gateway.addr(),
        &root,
        &file,
        "textDocument/documentSymbol",
        serde_json::json!({}),
    )
    .await
    .unwrap();
    slow.store(true, Ordering::SeqCst);
    let before = gateway.calls();
    let error = pooled_query_with_budget(
        gateway.addr(),
        &root,
        &file,
        "textDocument/documentSymbol",
        serde_json::json!({}),
        std::time::Duration::from_secs(2),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("timeout running textDocument/documentSymbol"),
        "{error}"
    );
    assert_eq!(
        gateway.calls(),
        before + 1,
        "a timeout must not replay the request"
    );
    let (_, key) = pool_key(gateway.addr(), &root, &file);
    assert!(session_slot(&key).await.lock().await.is_none());
    pooled_query(
        gateway.addr(),
        &root,
        &file,
        "textDocument/documentSymbol",
        serde_json::json!({}),
    )
    .await
    .unwrap();
    assert_eq!(
        handshakes.load(Ordering::SeqCst),
        2,
        "the next query reconnects"
    );
}
