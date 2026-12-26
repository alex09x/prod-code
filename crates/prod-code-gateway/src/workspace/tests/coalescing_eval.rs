/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use crate::workspace::manager::WorkspaceManager;
use crate::workspace::shared::SharedWorkspace;
use crate::workspace::types::unix_now;

#[tokio::test]
async fn test_leader_follower_coalescing() {
    let manager = Arc::new(WorkspaceManager::with_admission(Arc::new(
        crate::admission::Admission::unbounded(),
    )));
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_path_buf();

    // Concurrent requests for the same workspace
    let m1 = Arc::clone(&manager);
    let r1 = root.clone();
    let handle1 = tokio::spawn(async move { m1.get_or_load(&r1, "rust").await.unwrap() });

    let m2 = Arc::clone(&manager);
    let r2 = root.clone();
    let handle2 = tokio::spawn(async move { m2.get_or_load(&r2, "rust").await.unwrap() });

    let (ws1, ws2) = tokio::join!(handle1, handle2);
    let ws1 = ws1.unwrap();
    let ws2 = ws2.unwrap();

    // Both sessions share the exact same Arc instance in memory!
    assert!(Arc::ptr_eq(ws1.workspace(), ws2.workspace()));
    assert_eq!(manager.loaded_count().await, 1);
    assert_eq!(ws1.active_sessions.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn test_single_owner_detection() {
    let manager = Arc::new(WorkspaceManager::with_admission(Arc::new(
        crate::admission::Admission::unbounded(),
    )));
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_path_buf();
    let wt1 = PathBuf::from("/test/repo/worktree-1");
    let wt2 = PathBuf::from("/test/repo/worktree-2");

    let view1 = manager
        .register_session_view(
            1,
            wt1.clone(),
            manager.get_or_load(&root, "rust").await.unwrap(),
        )
        .await;
    assert!(view1.is_single_owner(), "First agent on wt1 is sole owner");

    let view2 = manager
        .register_session_view(
            2,
            wt2.clone(),
            manager.get_or_load(&root, "rust").await.unwrap(),
        )
        .await;
    assert!(view2.is_single_owner(), "First agent on wt2 is sole owner");

    // Second session attaches to wt1
    let view3 = manager
        .register_session_view(
            3,
            wt1.clone(),
            manager.get_or_load(&root, "rust").await.unwrap(),
        )
        .await;
    assert!(
        !view3.is_single_owner(),
        "Second agent on wt1 is NOT sole owner"
    );
    assert!(
        !view1.is_single_owner(),
        "First agent on wt1 direct-edit exclusivity was revoked when second session joined"
    );

    // Cleanup
    manager.unregister_session_view(view1).await;
    manager.unregister_session_view(view2).await;
    manager.unregister_session_view(view3).await;
}

#[tokio::test]
async fn session_retirement_restores_ridx_document_contents() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    let src_dir = root.join("src");
    std::fs::create_dir_all(&src_dir).unwrap();
    let cargo_toml = root.join("Cargo.toml");
    std::fs::write(
        &cargo_toml,
        r#"[package]
name = "fast_path_fixture"
version = "0.1.0"
edition = "2021"

[lib]
path = "src/lib.rs"
"#,
    )
    .unwrap();
    let lib_path = src_dir.join("lib.rs");
    std::fs::write(&lib_path, "pub const BASE_VAL: u32 = 100;\n").unwrap();

    let manager = Arc::new(WorkspaceManager::new());
    let lease = manager.get_or_load(&root, "rust").await.unwrap();
    let engine = Arc::clone(lease.generic_engine.as_ref().unwrap());
    let view = manager.register_session_view(1, root.clone(), lease).await;
    let uri = url::Url::from_file_path(&lib_path).unwrap().to_string();
    engine.send_session_notification(1,"textDocument/didOpen",serde_json::json!({
        "textDocument":{"uri":uri,"languageId":"rust","version":1,"text":"pub fn direct_added() {}"}
    })).await.unwrap();
    let params = serde_json::json!({"textDocument":{"uri":uri}});
    let before = engine
        .send_request("textDocument/documentSymbol", params.clone())
        .await
        .unwrap();
    assert!(before["result"].to_string().contains("direct_added"));
    manager.unregister_session_view(view).await;
    let after = engine
        .send_request("textDocument/documentSymbol", params)
        .await
        .unwrap();
    assert!(after["result"].to_string().contains("BASE_VAL"), "{after}");
    assert!(!after["result"].to_string().contains("direct_added"));
}

#[tokio::test]
async fn test_evict_idle_drops_only_idle_unused_workspaces() {
    let manager = WorkspaceManager::new();
    let idle = Arc::new(SharedWorkspace::new(
        PathBuf::from("/srv/ws/idle"),
        "rust".to_string(),
        None,
        None,
        None,
        None,
    ));
    idle.last_used.store(unix_now() - 7200, Ordering::Relaxed);
    let busy = Arc::new(SharedWorkspace::new(
        PathBuf::from("/srv/ws/busy"),
        "rust".to_string(),
        None,
        None,
        None,
        None,
    ));
    busy.last_used.store(unix_now() - 7200, Ordering::Relaxed);
    busy.active_sessions.store(1, Ordering::Relaxed);
    let fresh = Arc::new(SharedWorkspace::new(
        PathBuf::from("/srv/ws/fresh"),
        "rust".to_string(),
        None,
        None,
        None,
        None,
    ));
    manager.insert_ready_for_test(idle).await;
    manager.insert_ready_for_test(busy).await;
    manager.insert_ready_for_test(fresh).await;

    let evicted = manager.evict_idle(Duration::from_secs(3600)).await;
    assert_eq!(evicted, vec![PathBuf::from("/srv/ws/idle")]);
    assert_eq!(manager.loaded_count().await, 2);
    assert!(manager.is_loaded(Path::new("/srv/ws/busy")).await);
    assert!(!manager.is_loaded(Path::new("/srv/ws/idle")).await);
}

/// Rust Intelligence ends the build of an index when it is stopped. A first index that nobody
/// waited for started again with every question.
#[cfg(unix)]
#[tokio::test]
async fn an_engine_that_builds_an_index_is_kept_longer() {
    let dir = tempfile::tempdir().unwrap();
    // Until its first report a server counts as one that is at work.
    let settings = |settle: u64| prod_code_engine_generic::GenericLspConfig {
        ready: prod_code_protocol::readiness::ReadySignal::Progress,
        settle: Duration::from_secs(settle),
        ..Default::default()
    };
    let manager = WorkspaceManager::new();
    let mut roots = Vec::new();
    let cases = [
        ("builds", 600, 4000),
        ("crashed", 600, 4000),
        ("done", 0, 4000),
        ("old", 600, 9000),
    ];
    for (name, settle, idle_for) in cases {
        let root = dir.path().join(name);
        std::fs::create_dir_all(&root).unwrap();
        // The scripted server fails on an answer that is no object.
        let answers = serde_json::json!({"test/crash": 1});
        let server =
            crate::lsp::test_support::ridx_server_answering(&root, answers, settings(settle));
        let server = Arc::new(server.await);
        if name == "crashed" {
            let ended = server
                .send_request("test/crash", serde_json::json!({}))
                .await;
            assert!(ended.is_err() && !server.is_alive());
        }
        let server = Some(server);
        let workspace =
            SharedWorkspace::new(root.clone(), "rust".to_string(), server, None, None, None);
        assert_eq!(workspace.is_indexing(), matches!(name, "builds" | "old"));
        workspace
            .last_used
            .store(unix_now() - idle_for, Ordering::Relaxed);
        manager.insert_ready_for_test(Arc::new(workspace)).await;
        roots.push(root);
    }
    let mut evicted = manager.evict_idle(Duration::from_secs(3600)).await;
    evicted.sort();
    assert_eq!(evicted, roots[1..]);
    assert_eq!(manager.evict_idle(Duration::ZERO).await, roots[..1]);
}
