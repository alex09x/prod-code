/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A synced Cargo manifest over a session served by Rust Intelligence (#2111).

use super::*;

fn file(path: &str, text: &str) -> FileDelta {
    FileDelta {
        relative_path: path.to_string(),
        content: Some(text.as_bytes().to_vec()),
        is_executable: false,
    }
}

/// Rust Intelligence is told of a synced `Cargo.toml` and `Cargo.lock` and reindexes for them:
/// the session goes on, where unloading closed it with "workspace project model changed;
/// reconnect" and restarted the server.
#[cfg(unix)]
#[tokio::test]
async fn syncing_a_cargo_manifest_keeps_a_rust_intelligence_session() {
    let storage = tempfile::tempdir().unwrap();
    let root = storage.path().join("ws");
    std::fs::create_dir_all(&root).unwrap();
    let engine = Arc::new(crate::lsp::test_support::ridx_server(&root).await);
    let workspace = Arc::new(workspace::SharedWorkspace::new(
        root.clone(),
        "rust".to_string(),
        None,
        None,
        Some(Arc::clone(&engine)),
        None,
    ));
    let mut invalidation = workspace.rebalance_tx.subscribe();
    let manager = workspace::WorkspaceManager::new();
    let lease = workspace::WorkspaceLease::acquire(workspace);
    let view = manager.register_session_view(1, root, lease).await;
    let (raw_tx, mut raw_rx) = rapidfire::mpsc::bounded(8);
    let out_tx = SharedOutputSender::new(raw_tx, std::time::Duration::from_secs(1));

    handle_session_sync(
        SyncRequest {
            client_workspace_root: "/tmp/ws".to_string(),
            symlinks: None,
            files: vec![
                file(
                    "Cargo.toml",
                    "[package]\nname = \"ws\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
                ),
                file("crates/core/Cargo.lock", "version = 4\n"),
            ],
            clean_others: false,
            base_workspace_name: Some("ws".to_string()),
        },
        &view,
        &out_tx,
    )
    .await;

    assert!(matches!(
        raw_rx.recv().await.unwrap().message,
        WireMessage::SyncResponse(_)
    ));
    assert!(
        !view
            .accounted
            .unloaded
            .load(std::sync::atomic::Ordering::SeqCst)
    );
    assert!(
        invalidation.try_recv().is_err(),
        "the session is not asked to reconnect"
    );
    let events = engine
        .send_request("test/events", serde_json::Value::Null)
        .await
        .unwrap()
        .to_string();
    assert!(
        events.contains("workspace/didChangeWatchedFiles")
            && events.contains("ws/Cargo.toml")
            && events.contains("crates/core/Cargo.lock"),
        "{events}"
    );
}
