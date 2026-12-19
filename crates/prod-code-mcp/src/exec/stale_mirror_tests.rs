/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Stale-mirror regressions: a local edit that git's stat cache cannot see (same size, same
//! mtime) reaches the node before exec, test and check calls, and a file that cannot be
//! confirmed synced makes the call warn that the node copy may be stale.

use crate::sync::{apply_pulled_files_for, clear_sync_cache_for};
use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{
    ExecChunk, ExecExit, FileDelta, ProdCodeCodec, SyncProbeResponse, SyncResponse, WireMessage,
};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use tokio::net::TcpListener;
use tokio_util::codec::Framed;

type Mirror = Arc<Mutex<HashMap<String, Vec<u8>>>>;

const OLD: &[u8] = b"pub fn a() -> u8 { 1 }\n";
const NEW: &[u8] = b"pub fn a() -> u8 { 2 }\n";

fn git(root: &Path, args: &[&str]) -> bool {
    std::process::Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@e"])
        .args(args)
        .current_dir(root)
        .status()
        .is_ok_and(|s| s.success())
}

fn set_mtime(path: &Path, when: SystemTime) {
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(when).unwrap();
}

fn old_mtime() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000)
}

/// A committed crate whose git cannot see a same-size, same-mtime rewrite: stat checks are
/// minimal and the file's mtime is long before the index was written.
fn checkout() -> Option<tempfile::TempDir> {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    if !git(&root, &["init", "-q"]) {
        return None;
    }
    assert!(git(&root, &["config", "core.checkStat", "minimal"]));
    assert!(git(&root, &["config", "core.trustctime", "false"]));
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"m\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(root.join("src/lib.rs"), OLD).unwrap();
    set_mtime(&root.join("src/lib.rs"), old_mtime());
    assert!(git(&root, &["add", "."]));
    assert!(git(&root, &["commit", "-qm", "base"]));
    Some(temp)
}

fn rewrite_in_place(root: &Path, content: &[u8]) {
    let path = root.join("src/lib.rs");
    assert_eq!(
        std::fs::metadata(&path).unwrap().len(),
        content.len() as u64
    );
    std::fs::write(&path, content).unwrap();
    set_mtime(&path, old_mtime());
}

/// A gateway that serves every connection, with one mirror for the whole test.
async fn gateway(mirror: Mirror) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let mirror = Arc::clone(&mirror);
            tokio::spawn(async move {
                let mut framed = Framed::new(socket, ProdCodeCodec::new());
                while let Some(Ok(msg)) = framed.next().await {
                    match msg {
                        WireMessage::SyncProbeRequest(req) => {
                            let missing = {
                                let guard = mirror.lock().unwrap();
                                req.files
                                    .iter()
                                    .filter(|s| !guard.contains_key(&s.relative_path))
                                    .map(|s| s.relative_path.clone())
                                    .collect()
                            };
                            let probe = SyncProbeResponse {
                                server_workspace_root: "/mirror".into(),
                                seeded: false,
                                files_deleted: 0,
                                missing,
                            };
                            framed
                                .send(WireMessage::SyncProbeResponse(probe))
                                .await
                                .unwrap();
                        }
                        WireMessage::SyncRequest(req) => {
                            let mut updated = 0;
                            for f in req.files {
                                match f.content {
                                    Some(data) => {
                                        updated += 1;
                                        mirror.lock().unwrap().insert(f.relative_path, data);
                                    }
                                    None => {
                                        mirror.lock().unwrap().remove(&f.relative_path);
                                    }
                                }
                            }
                            let resp = SyncResponse {
                                server_workspace_root: "/mirror".into(),
                                files_updated: updated,
                                files_deleted: 0,
                                bytes_transferred: 0,
                                duration_ms: 1,
                                workspace_was_fresh: false,
                                stale_paths: vec![],
                            };
                            framed.send(WireMessage::SyncResponse(resp)).await.unwrap();
                        }
                        WireMessage::ExecRequest(_) => {
                            let chunk = ExecChunk {
                                stderr: false,
                                data: Some(b"ran\n".to_vec()),
                            };
                            framed.send(WireMessage::ExecChunk(chunk)).await.unwrap();
                            let exit = ExecExit {
                                exit_code: Some(0),
                                duration_ms: 2,
                                server_workspace_root: "/mirror".into(),
                                timed_out: false,
                                error: None,
                                usage: None,
                                platform: None,
                            };
                            framed.send(WireMessage::ExecExit(exit)).await.unwrap();
                        }
                        WireMessage::Disconnect { .. } => break,
                        other => panic!("unexpected frame: {other:?}"),
                    }
                }
            });
        }
    });
    addr
}

async fn exec(addr: std::net::SocketAddr, root: &Path) -> String {
    let mut streamed = String::new();
    super::run_remote(
        addr,
        root,
        None,
        vec!["true".into()],
        vec![],
        30,
        false,
        |_, data| streamed.push_str(&String::from_utf8_lossy(data)),
    )
    .await
    .unwrap();
    streamed
}

async fn check(addr: std::net::SocketAddr, root: &Path, tool: &str) -> String {
    let result = crate::tools::editor_handlers::check::handle_check(
        addr,
        root,
        tool,
        &serde_json::json!({}),
    )
    .await
    .unwrap();
    let crate::protocol::McpContentItem::Text { text } = &result.content[0];
    text.clone()
}

fn node_copy(mirror: &Mirror) -> Vec<u8> {
    mirror.lock().unwrap().get("src/lib.rs").cloned().unwrap()
}

#[tokio::test]
async fn same_size_same_mtime_rewrite_reaches_the_node_before_exec_and_test() {
    let Some(temp) = checkout() else { return };
    let root = std::fs::canonicalize(temp.path()).unwrap();
    for tool in ["code_exec", "code_test"] {
        let mirror = Mirror::default();
        let addr = gateway(Arc::clone(&mirror)).await;
        if tool == "code_exec" {
            exec(addr, &root).await;
        } else {
            check(addr, &root, tool).await;
        }
        assert_eq!(node_copy(&mirror), OLD);
        rewrite_in_place(&root, NEW);
        if tool == "code_exec" {
            exec(addr, &root).await;
        } else {
            check(addr, &root, tool).await;
        }
        assert_eq!(node_copy(&mirror), NEW, "{tool}");
        rewrite_in_place(&root, OLD);
        clear_sync_cache_for(&root, &addr.to_string());
    }
}

#[tokio::test]
async fn code_check_after_a_hidden_local_edit_sends_the_new_content() {
    let Some(temp) = checkout() else { return };
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let mirror = Mirror::default();
    let addr = gateway(Arc::clone(&mirror)).await;
    check(addr, &root, "code_check").await;
    assert_eq!(node_copy(&mirror), OLD);
    rewrite_in_place(&root, NEW);
    let text = check(addr, &root, "code_check").await;
    assert_eq!(node_copy(&mirror), NEW);
    assert!(!text.contains("may be stale"), "{text}");
    clear_sync_cache_for(&root, &addr.to_string());
}

#[tokio::test]
async fn a_local_edit_after_a_node_write_back_reaches_the_node() {
    let Some(temp) = checkout() else { return };
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let mirror = Mirror::default();
    let addr = gateway(Arc::clone(&mirror)).await;
    let node = addr.to_string();
    exec(addr, &root).await;
    // The node rewrote the file and the client wrote it back.
    let pulled = FileDelta {
        relative_path: "src/lib.rs".into(),
        content: Some(NEW.to_vec()),
        is_executable: false,
    };
    apply_pulled_files_for(&root, &node, &[pulled]).unwrap();
    mirror
        .lock()
        .unwrap()
        .insert("src/lib.rs".into(), NEW.to_vec());
    // Then the user edits it locally, back to the original bytes and the original mtime.
    rewrite_in_place(&root, OLD);
    for tool in ["code_exec", "code_check"] {
        if tool == "code_exec" {
            exec(addr, &root).await;
        } else {
            check(addr, &root, tool).await;
        }
        assert_eq!(node_copy(&mirror), OLD, "{tool}");
        mirror
            .lock()
            .unwrap()
            .insert("src/lib.rs".into(), NEW.to_vec());
        apply_pulled_files_for(
            &root,
            &node,
            &[FileDelta {
                relative_path: "src/lib.rs".into(),
                content: Some(NEW.to_vec()),
                is_executable: false,
            }],
        )
        .unwrap();
        rewrite_in_place(&root, OLD);
    }
    clear_sync_cache_for(&root, &node);
}

#[cfg(unix)]
#[tokio::test]
async fn a_file_that_cannot_be_confirmed_synced_warns_the_node_copy_may_be_stale() {
    let Some(temp) = checkout() else { return };
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let mirror = Mirror::default();
    let addr = gateway(Arc::clone(&mirror)).await;
    assert!(!exec(addr, &root).await.contains("may be stale"));
    // Replaced by a link out of the checkout: it cannot be read for upload.
    std::fs::remove_file(root.join("src/lib.rs")).unwrap();
    std::os::unix::fs::symlink("/etc/hostname", root.join("src/lib.rs")).unwrap();
    let streamed = exec(addr, &root).await;
    assert!(
        streamed.contains("the node copy may be stale") && streamed.contains("src/lib.rs"),
        "{streamed}"
    );
    let text = check(addr, &root, "code_check").await;
    assert!(text.contains("the node copy may be stale"), "{text}");
    clear_sync_cache_for(&root, &addr.to_string());
}
