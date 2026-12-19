/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A sync to one node never decides what another node receives (#2271).

use super::*;
use futures_util::StreamExt;
use prod_code_protocol::{SyncProbeResponse, SyncResponse, content_hash};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

type Store = Arc<Mutex<HashMap<String, Vec<u8>>>>;

/// A gateway holding `store` as its copy: a probe names the files whose content differs,
/// an upload writes them.
/// Reached over a Unix socket, as a registered worker is: no `host:port` names it.
async fn node(store: Store, socket: &Path) -> Framed<AnyStream, ProdCodeCodec> {
    let listener = tokio::net::UnixListener::bind(socket).unwrap();
    tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut gateway = Framed::new(socket, ProdCodeCodec::new());
        while let Some(Ok(message)) = gateway.next().await {
            let answer = match message {
                WireMessage::SyncProbeRequest(probe) => {
                    let held = store.lock().unwrap();
                    let missing = probe
                        .files
                        .iter()
                        .filter(|f| {
                            held.get(&f.relative_path)
                                .is_none_or(|bytes| content_hash(bytes) != f.hash)
                        })
                        .map(|f| f.relative_path.clone())
                        .collect();
                    WireMessage::SyncProbeResponse(SyncProbeResponse {
                        server_workspace_root: "/srv/ws".to_string(),
                        seeded: false,
                        files_deleted: 0,
                        missing,
                    })
                }
                WireMessage::SyncRequest(req) => {
                    let mut held = store.lock().unwrap();
                    for file in &req.files {
                        match &file.content {
                            Some(bytes) => {
                                held.insert(file.relative_path.clone(), bytes.clone());
                            }
                            None => {
                                held.remove(&file.relative_path);
                            }
                        }
                    }
                    WireMessage::SyncResponse(SyncResponse {
                        server_workspace_root: "/srv/ws".to_string(),
                        files_updated: req.files.len(),
                        files_deleted: 0,
                        bytes_transferred: 0,
                        duration_ms: 1,
                        workspace_was_fresh: false,
                        stale_paths: Vec::new(),
                    })
                }
                _ => continue,
            };
            if gateway.send(answer).await.is_err() {
                return;
            }
        }
    });
    let stream = tokio::net::UnixStream::connect(socket).await.unwrap();
    let label = format!("unix:{}", socket.display());
    Framed::new(
        AnyStream::Unix(stream).with_label(label),
        ProdCodeCodec::new(),
    )
}

fn git(root: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(root)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn identity() -> WorkspaceIdentity {
    WorkspaceIdentity {
        name: "ws".to_string(),
        base: None,
    }
}

fn snapshot(store: &Store) -> HashMap<String, Vec<u8>> {
    store.lock().unwrap().clone()
}

/// A node whose copy is older than its watermark (it lost an upload) is brought back to the
/// checkout's state by the confirmation; a node holding the checkout's copy is left unchanged.
#[tokio::test]
async fn a_confirmation_repairs_a_node_whose_copy_is_older_than_its_watermark() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let sockets = tempfile::tempdir().unwrap();
    crate::sync::cache::clear_sync_cache(root);
    std::fs::write(root.join("a.rs"), "// a v1\n").unwrap();
    git(root, &["init", "-q"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "initial"]);
    std::fs::write(root.join("a.rs"), "// a v2\n").unwrap();

    let store: Store = Store::default();
    let mut gateway = node(store.clone(), &sockets.path().join("n.sock")).await;
    push_workspace_sync(&mut gateway, root, &identity(), None)
        .await
        .unwrap();
    assert_eq!(snapshot(&store)["a.rs"], b"// a v2\n");

    // The node holds the old copy while its watermark records v2.
    store
        .lock()
        .unwrap()
        .insert("a.rs".to_string(), b"// a v1\n".to_vec());
    crate::sync::confirm_node_mirror(&mut gateway, root, &identity())
        .await
        .unwrap();
    assert_eq!(snapshot(&store)["a.rs"], b"// a v2\n");
    // Now confirmed: a second confirmation sends nothing and passes.
    crate::sync::confirm_node_mirror(&mut gateway, root, &identity())
        .await
        .unwrap();
    crate::sync::cache::clear_sync_cache(root);
}

/// A CLI sync pinned to node B, then local edits, then a sync to node A: A gets every file
/// that differs from its own copy, whatever B was sent.
#[tokio::test]
async fn a_sync_to_node_b_does_not_make_node_a_skip_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let sockets = tempfile::tempdir().unwrap();
    crate::sync::cache::clear_sync_cache(root);
    let names = ["a.rs", "b.rs", "c.rs", "d.rs"];
    for name in names {
        std::fs::write(root.join(name), format!("// {name} v1\n")).unwrap();
    }
    git(root, &["init", "-q"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "initial"]);

    // Node A holds the old copy; node B is synced first.
    let a_store: Store = Arc::new(Mutex::new(
        names
            .iter()
            .map(|n| (n.to_string(), format!("// {n} v1\n").into_bytes()))
            .collect(),
    ));
    let b_store: Store = Store::default();
    let mut node_b = node(b_store.clone(), &sockets.path().join("b.sock")).await;
    push_workspace_sync(&mut node_b, root, &identity(), None)
        .await
        .unwrap();
    assert_eq!(snapshot(&b_store).len(), names.len());
    let b_node = gateway_node(&node_b);

    std::fs::write(root.join("a.rs"), "// a v2\n").unwrap();
    std::fs::write(root.join("new.rs"), "// new\n").unwrap();
    std::fs::write(root.join("b.rs"), "// b v2\n").unwrap();
    std::fs::write(root.join("c.rs"), "// c v2\n").unwrap();

    let mut node_a = node(a_store.clone(), &sockets.path().join("a.sock")).await;
    let a_node = gateway_node(&node_a);
    assert_ne!(a_node, b_node);
    let b_before = crate::sync::cache::load_sync_cache_for(root, &b_node).files;
    push_workspace_sync(&mut node_a, root, &identity(), None)
        .await
        .unwrap();

    let held = snapshot(&a_store);
    for (name, body) in [
        ("a.rs", "// a v2\n"),
        ("new.rs", "// new\n"),
        ("b.rs", "// b v2\n"),
        ("c.rs", "// c v2\n"),
        ("d.rs", "// d.rs v1\n"),
    ] {
        assert_eq!(
            held.get(name).map(Vec::as_slice),
            Some(body.as_bytes()),
            "{name}"
        );
    }
    // Node B's acknowledged state is untouched by the sync to node A.
    let b_after = crate::sync::cache::load_sync_cache_for(root, &b_node).files;
    assert_eq!(b_before.len(), b_after.len());
    assert!(
        b_after
            .iter()
            .all(|(p, e)| b_before.get(p).is_some_and(|old| old.matches(e)))
    );
    crate::sync::cache::clear_sync_cache(root);
}
