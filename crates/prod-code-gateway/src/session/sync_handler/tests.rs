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

/// The search index is told of the files of an open session. The session is that of a project
/// inside of the workspace that was searched.
#[tokio::test]
async fn files_that_a_session_sends_are_searched() {
    let storage = tempfile::tempdir().unwrap();
    let root = storage.path().join("ws");
    let project = root.join("tools/zoo");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("a.rs"), "pub fn paint_the_fence() {}\n").unwrap();
    let indexes = crate::search::SearchIndexes::new();
    let names = |query: &str| {
        let hits = indexes.search(&root, query, 5, None).hits;
        hits.into_iter().map(|hit| hit.name).collect::<Vec<_>>()
    };
    assert_eq!(names("fence"), ["paint_the_fence"]);

    let manager = workspace::WorkspaceManager::new();
    manager.record_search(indexes.clone());
    let engine = "generic-lsp".to_string();
    let workspace =
        workspace::SharedWorkspace::new(project.clone(), engine, None, None, None, None);
    let lease = workspace::WorkspaceLease::acquire(Arc::new(workspace));
    let view = manager.register_session_view(1, project, lease).await;
    let (raw_tx, mut raw_rx) = rapidfire::mpsc::bounded(8);
    let out_tx = SharedOutputSender::new(raw_tx, std::time::Duration::from_secs(1));
    let request = SyncRequest {
        client_workspace_root: "/tmp/ws/tools/zoo".to_string(),
        symlinks: None,
        files: vec![
            delta("a.rs", Some("pub fn water_the_zebra() {}\n"), false),
            delta("b.rs", Some("pub fn feed_the_zebra() {}\n"), false),
        ],
        clean_others: false,
        base_workspace_name: Some("ws".to_string()),
    };
    handle_session_sync(request, &view, &out_tx).await;
    raw_rx.recv().await.unwrap();
    let mut found = names("zebra");
    found.sort();
    assert_eq!(found, ["feed_the_zebra", "water_the_zebra"]);
    assert_eq!(names("fence"), [""; 0]);
}

#[cfg(unix)]
#[tokio::test]
async fn session_sync_rejects_absolute_parent_and_symlink_paths() {
    use std::os::unix::fs::symlink;

    let storage = tempfile::tempdir().unwrap();
    let outside = storage.path();
    let root = storage.path().join("ws");
    std::fs::create_dir_all(&root).unwrap();
    symlink(outside, root.join("linked")).unwrap();

    let victim = outside.join("victim.txt");
    std::fs::write(&victim, b"keep").unwrap();
    let absolute_write = outside.join("absolute-escape.txt");
    let parent_write = storage.path().join("parent-escape.txt");
    let symlink_write = outside.join("symlink-escape.txt");

    let workspace = Arc::new(workspace::SharedWorkspace::new(
        root.clone(),
        "generic-lsp".to_string(),
        None,
        None,
        None,
        None,
    ));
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
                FileDelta {
                    relative_path: "../parent-escape.txt".to_string(),
                    content: Some(b"parent".to_vec()),
                    is_executable: false,
                },
                FileDelta {
                    relative_path: absolute_write.to_string_lossy().into_owned(),
                    content: Some(b"absolute".to_vec()),
                    is_executable: false,
                },
                FileDelta {
                    relative_path: "linked/symlink-escape.txt".to_string(),
                    content: Some(b"symlink".to_vec()),
                    is_executable: false,
                },
                FileDelta {
                    relative_path: "../victim.txt".to_string(),
                    content: None,
                    is_executable: false,
                },
            ],
            clean_others: false,
            base_workspace_name: Some("ws".to_string()),
        },
        &view,
        &out_tx,
    )
    .await;

    let response = raw_rx.recv().await.unwrap().message;
    let WireMessage::SyncResponse(response) = response else {
        panic!("expected sync response");
    };
    assert_eq!(response.files_updated, 0);
    assert_eq!(response.files_deleted, 0);
    for rejected in [
        "../parent-escape.txt",
        absolute_write.to_str().unwrap(),
        "linked/symlink-escape.txt",
        "../victim.txt",
    ] {
        assert!(
            response.stale_paths.iter().any(|path| path == rejected),
            "invalid path should be retried: {rejected:?}; stale paths: {:?}",
            response.stale_paths
        );
    }
    assert!(!parent_write.exists());
    assert!(!absolute_write.exists());
    assert!(!symlink_write.exists());
    assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
}

fn delta(path: &str, content: Option<&str>, is_executable: bool) -> FileDelta {
    FileDelta {
        relative_path: path.to_string(),
        content: content.map(|c| c.as_bytes().to_vec()),
        is_executable,
    }
}

#[cfg(unix)]
#[tokio::test]
async fn session_sync_writes_deletes_and_reports_what_it_could_not_write() {
    let storage = tempfile::tempdir().unwrap();
    let root = storage.path().join("ws");
    for (rel, body) in [
        ("exists.txt", "old"),
        ("gone.txt", "bye"),
        ("old/dir/gone.txt", "x"),
    ] {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }
    std::fs::create_dir_all(root.join("blocked")).unwrap();
    let workspace = Arc::new(workspace::SharedWorkspace::new(
        root.clone(),
        "generic-lsp".to_string(),
        None,
        None,
        None,
        None,
    ));
    let manager = workspace::WorkspaceManager::new();
    let lease = workspace::WorkspaceLease::acquire(workspace);
    let view = manager.register_session_view(1, root.clone(), lease).await;
    let (raw_tx, mut raw_rx) = rapidfire::mpsc::bounded(8);
    let out_tx = SharedOutputSender::new(raw_tx, std::time::Duration::from_secs(1));

    handle_session_sync(
        SyncRequest {
            client_workspace_root: "/tmp/ws".to_string(),
            symlinks: None,
            files: vec![
                delta("new/dir/created.txt", Some("fresh"), false),
                delta("exists.txt", Some("newer text"), false),
                delta("run.sh", Some("#!/bin/sh\n"), true),
                delta("blocked", Some("a file where a directory is"), false),
                delta("gone.txt", None, false),
                delta("old/dir/gone.txt", None, false),
                delta("never-there.txt", None, false),
            ],
            clean_others: true,
            base_workspace_name: Some("ws".to_string()),
        },
        &view,
        &out_tx,
    )
    .await;

    let WireMessage::SyncResponse(response) = raw_rx.recv().await.unwrap().message else {
        panic!("expected sync response");
    };
    assert_eq!(response.files_updated, 3);
    assert_eq!(response.files_deleted, 2);
    assert_eq!(
        response.bytes_transferred,
        "fresh".len()
            + "newer text".len()
            + "#!/bin/sh\n".len()
            + "a file where a directory is".len()
    );
    assert_eq!(response.stale_paths, ["blocked"]);
    assert_eq!(response.server_workspace_root, root.to_string_lossy());
    assert!(!response.workspace_was_fresh);
    assert_eq!(
        std::fs::read_to_string(root.join("new/dir/created.txt")).unwrap(),
        "fresh"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("exists.txt")).unwrap(),
        "newer text"
    );
    assert!(
        root.join("blocked").is_dir(),
        "the directory was not replaced"
    );
    assert!(!root.join("gone.txt").exists());
    assert!(
        !root.join("old").exists(),
        "the emptied directories are pruned too"
    );
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(root.join("run.sh"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o111, 0o111);
}

#[tokio::test]
async fn syncing_a_project_manifest_retires_the_session_after_its_response() {
    let storage = tempfile::tempdir().unwrap();
    let root = storage.path().join("ws");
    std::fs::create_dir_all(&root).unwrap();
    let workspace = Arc::new(workspace::SharedWorkspace::new(
        root.clone(),
        "rust".to_string(),
        None,
        None,
        None,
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
            files: vec![delta(
                "Cargo.toml",
                Some("[package]\nname = \"ws\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
                false,
            )],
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
    assert!(view.accounted.has_stale_manifests());
    assert_eq!(
        invalidation.recv().await.unwrap().1.as_deref(),
        Some(prod_code_protocol::WORKSPACE_MODEL_CHANGED_REASON)
    );
}

/// A sync over an open session creates the tracked links and acknowledges the manifest, as the
/// other path does: without the acknowledgement the client takes the gateway for an old one and
/// refuses every command in a checkout that has tracked symlinks (#1996).
#[cfg(unix)]
#[tokio::test]
async fn session_sync_creates_tracked_symlinks_and_acknowledges_them() {
    let storage = tempfile::tempdir().unwrap();
    let root = storage.path().join("ws");
    std::fs::create_dir_all(&root).unwrap();
    let workspace = Arc::new(workspace::SharedWorkspace::new(
        root.clone(),
        "generic-lsp".to_string(),
        None,
        None,
        None,
        None,
    ));
    let manager = workspace::WorkspaceManager::new();
    let lease = workspace::WorkspaceLease::acquire(workspace);
    let view = manager.register_session_view(1, root.clone(), lease).await;
    let (raw_tx, mut raw_rx) = rapidfire::mpsc::bounded(8);
    let out_tx = SharedOutputSender::new(raw_tx, std::time::Duration::from_secs(1));

    handle_session_sync(
        SyncRequest {
            client_workspace_root: "/tmp/ws".to_string(),
            symlinks: Some(vec![prod_code_protocol::messages::sync::SyncSymlink {
                relative_path: "app/_bindings".into(),
                target: "../generated".into(),
            }]),
            files: vec![delta("generated/api.swift", Some("struct Api {}"), false)],
            clean_others: false,
            base_workspace_name: Some("ws".to_string()),
        },
        &view,
        &out_tx,
    )
    .await;

    let WireMessage::SyncResponse(response) = raw_rx.recv().await.unwrap().message else {
        panic!("expected sync response");
    };
    assert!(
        response
            .stale_paths
            .iter()
            .any(|path| path == prod_code_protocol::messages::sync::SYNC_SYMLINKS_ACK),
        "{:?}",
        response.stale_paths
    );
    assert_eq!(
        std::fs::read_link(root.join("app/_bindings")).unwrap(),
        std::path::Path::new("../generated")
    );
    assert_eq!(
        std::fs::read_to_string(root.join("app/_bindings/api.swift")).unwrap(),
        "struct Api {}"
    );
}

/// #2106, over a session: a deleted directory link goes from the copy, its target stays.
#[cfg(unix)]
#[tokio::test]
async fn session_sync_removes_a_deleted_link() {
    let storage = tempfile::tempdir().unwrap();
    let root = storage.path().join("ws");
    std::fs::create_dir_all(root.join("core/ui")).unwrap();
    std::fs::write(root.join("core/ui/view.swift"), b"struct V {}").unwrap();
    std::fs::create_dir_all(root.join("app")).unwrap();
    std::os::unix::fs::symlink("../core/ui", root.join("app/_ui")).unwrap();
    let workspace = Arc::new(workspace::SharedWorkspace::new(
        root.clone(),
        "generic-lsp".to_string(),
        None,
        None,
        None,
        None,
    ));
    let manager = workspace::WorkspaceManager::new();
    let lease = workspace::WorkspaceLease::acquire(workspace);
    let view = manager.register_session_view(1, root.clone(), lease).await;
    let (raw_tx, mut raw_rx) = rapidfire::mpsc::bounded(8);
    let out_tx = SharedOutputSender::new(raw_tx, std::time::Duration::from_secs(1));

    handle_session_sync(
        SyncRequest {
            client_workspace_root: "/tmp/ws".to_string(),
            symlinks: None,
            files: vec![delta("app/_ui", None, false)],
            clean_others: false,
            base_workspace_name: Some("ws".to_string()),
        },
        &view,
        &out_tx,
    )
    .await;

    let WireMessage::SyncResponse(response) = raw_rx.recv().await.unwrap().message else {
        panic!("expected sync response");
    };
    assert!(
        response.stale_paths.is_empty(),
        "{:?}",
        response.stale_paths
    );
    assert_eq!(response.files_deleted, 1);
    assert!(std::fs::symlink_metadata(root.join("app/_ui")).is_err());
    assert!(root.join("core/ui/view.swift").is_file());
}
