/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The index state `code_status` reports for each loaded workspace with a ridx engine.

use super::test_support::ridx_server_answering;
use crate::workspace::{SharedWorkspace, WorkspaceManager};
use prod_code_protocol::IndexPhase;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

fn declaring_ridx() -> Value {
    json!({"result": {"capabilities": {"experimental": {"ridx": {
        "requestOptions": {"minVersion": 1},
        "methods": {"ridx/status": 2, "ridx/safeDelete": 2, "textDocument/diagnostic": 1}
    }}}}})
}

/// A loaded workspace at `root` whose ridx server reports `root_state` for its root.
async fn loaded(root: &Path, root_state: Value) -> Arc<SharedWorkspace> {
    std::fs::create_dir_all(root).unwrap();
    let mut entry = json!({"root": root.to_string_lossy()});
    entry
        .as_object_mut()
        .unwrap()
        .extend(root_state.as_object().unwrap().clone());
    let answers = json!({
        "initialize": declaring_ridx(),
        "ridx/status": {"result": {"roots": [entry]}},
    });
    let engine = ridx_server_answering(root, answers, Default::default()).await;
    engine.initialize().await.unwrap();
    Arc::new(SharedWorkspace::new(
        root.to_path_buf(),
        "rust".into(),
        None,
        None,
        Some(Arc::new(engine)),
        None,
    ))
}

/// A worktree workspace whose root is idle and unbuilt reads as not building and not built, an
/// indexed one as built, a failed one with its error (no path), and an engine without a ridx
/// index as unknown.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_loaded_workspace_reports_its_own_index_state() {
    let dir = tempfile::tempdir().unwrap();
    let manager = WorkspaceManager::new();
    let idle = json!({"indexed": false, "building": false});
    let built = json!({"indexed": true, "building": false});
    let failed = json!({"indexed": false, "building": false,
        "error": format!("cannot read {}/Cargo.toml", dir.path().display())});
    let building = json!({"indexed": false, "building": true});
    for (name, state) in [
        ("shop--wt-idle", idle),
        ("shop", built),
        ("shop--wt-failed", failed),
        ("shop--wt-building", building),
    ] {
        let ws = loaded(&dir.path().join(name), state).await;
        manager.insert_ready_for_test(ws).await;
    }
    manager
        .insert_ready_for_test(Arc::new(SharedWorkspace::new(
            dir.path().join("plain"),
            "go".into(),
            None,
            None,
            None,
            None,
        )))
        .await;

    let states = manager.index_states().await;
    let by = |name: &str| states.iter().find(|s| s.workspace == name).unwrap();
    assert_eq!(by("shop--wt-idle").phase, IndexPhase::Idle);
    assert_eq!(by("shop").phase, IndexPhase::Built);
    assert_eq!(by("shop--wt-building").phase, IndexPhase::Building);
    assert_eq!(by("plain").phase, IndexPhase::Unknown);
    let failed = by("shop--wt-failed");
    assert_eq!(failed.phase, IndexPhase::Failed);
    assert_eq!(failed.error.as_deref(), Some("cannot read Cargo.toml"));
    let text = serde_json::to_string(&states).unwrap();
    assert!(
        !text.contains(&dir.path().to_string_lossy().into_owned()),
        "{text}"
    );
}

/// A session's status counts every loaded workspace of the gateway and lists each one's state,
/// not only the session's own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_status_lists_every_loaded_workspace_with_its_state() {
    use crate::session::on_client_message;
    use crate::state::SessionMeta;
    use crate::workspace::session::SessionView;
    use prod_code_protocol::{PathTranslator, WireMessage};
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let manager = Arc::new(WorkspaceManager::new());
    let own = loaded(
        &dir.path().join("shop"),
        json!({"indexed": true, "building": false}),
    )
    .await;
    let other = loaded(
        &dir.path().join("shop--wt-idle"),
        json!({"indexed": false, "building": false}),
    )
    .await;
    manager.insert_ready_for_test(Arc::clone(&own)).await;
    manager.insert_ready_for_test(other).await;

    let root = own.root.clone();
    let view = SessionView {
        search: None,
        validation_guard: None,
        session_id: 1,
        worktree_root: root.clone(),
        workspace: Arc::clone(&own),
        accounted: own,
        is_single_owner: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        private_ridx: Default::default(),
        lease: None,
        owner: None,
    };
    let root_text = root.to_string_lossy().into_owned();
    let meta = Arc::new(SessionMeta {
        session_id: 1,
        client_name: "test".into(),
        agent: "test".into(),
        host: "test".into(),
        client_addr: "test".into(),
        workspace: "shop".into(),
        engine: "rust".into(),
        engine_root: root,
        storage_root: dir.path().to_path_buf(),
        metrics: Arc::new(crate::metrics::Metrics::new(dir.path().join("metrics"))),
        editor: false,
        redirects: false,
        edits: Default::default(),
        cancels: Arc::default(),
        workspace_manager: Some(manager),
    });
    let (raw_out, mut output_rx) = rapidfire::mpsc::bounded(4);
    let out = crate::session::SharedOutputSender::new(raw_out, Duration::from_secs(1));
    let translator = PathTranslator::new(&root_text, &root_text);
    let pending = Arc::new(tokio::sync::Mutex::new(Default::default()));

    on_client_message(
        Some(Ok(WireMessage::StatusRequest)),
        &out,
        &translator,
        &view,
        &meta,
        &pending,
    )
    .await;

    let WireMessage::StatusResponse(status) = output_rx.recv().await.unwrap().message else {
        panic!("expected a status response");
    };
    assert_eq!(status.loaded_workspaces, 2);
    let phase = |name: &str| {
        status
            .workspace_indexes
            .iter()
            .find(|s| s.workspace == name)
            .map(|s| s.phase)
    };
    assert_eq!(phase("shop"), Some(IndexPhase::Built));
    assert_eq!(phase("shop--wt-idle"), Some(IndexPhase::Idle));
    assert_eq!(status.workspace_indexes.len(), 2);
}
