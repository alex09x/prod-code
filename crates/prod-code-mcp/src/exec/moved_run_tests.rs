/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A run moved off a node that refused it for disk space must see the client's workspace on the
//! node it moved to: the fallback is confirmed to hold the checkout before the command starts
//! there, or the move is refused and names the stale mirror.

use crate::cluster::pin_scope::with_root_policy;
use crate::cluster::{Endpoint, NodePolicy, PinMode};
use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{
    ExecChunk, ExecExit, ProdCodeCodec, StatusResponse, SyncProbeResponse, SyncResponse,
    WireMessage, content_hash,
};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tokio_util::codec::Framed;

const OLD: &[u8] = b"pub fn a() -> u8 { 1 }\n";
/// The edited file: a check that rejects `{ 2 }` must fail against it.
const NEW: &[u8] = b"pub fn a() -> u8 { 2 }\n";
const REFUSAL: &str = "refused: node linux-7 has only 4% free on /srv/prod-code/ws";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Behaviour {
    /// Takes uploads and runs commands.
    Serves,
    /// Takes uploads, then refuses every command for disk space before it starts.
    RefusesForDisk,
    /// Acknowledges uploads without keeping them: a mirror that cannot take writes.
    DropsUploads,
}

type Mirror = Arc<Mutex<HashMap<String, Vec<u8>>>>;

/// A gateway with its own copy of the workspace.
struct Node {
    addr: SocketAddr,
    store: Mirror,
    /// The content of `src/lib.rs` each command ran against.
    ran: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl Node {
    async fn start(behaviour: Behaviour) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let store: Mirror = Arc::default();
        let ran: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
        let (held, executed) = (Arc::clone(&store), Arc::clone(&ran));
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let (held, executed) = (Arc::clone(&held), Arc::clone(&executed));
                tokio::spawn(serve(socket, behaviour, held, executed));
            }
        });
        Self { addr, store, ran }
    }

    fn copy(&self) -> Option<Vec<u8>> {
        self.store.lock().unwrap().get("src/lib.rs").cloned()
    }

    fn last_ran(&self) -> Option<Vec<u8>> {
        self.ran.lock().unwrap().last().cloned()
    }
}

async fn serve(
    socket: tokio::net::TcpStream,
    behaviour: Behaviour,
    store: Mirror,
    ran: Arc<Mutex<Vec<Vec<u8>>>>,
) {
    let mut framed = Framed::new(socket, ProdCodeCodec::new());
    while let Some(Ok(message)) = framed.next().await {
        let answer = match message {
            WireMessage::StatusRequest => WireMessage::StatusResponse(StatusResponse {
                detected_engines: vec!["rust".into()],
                platform: Some("linux x86_64".into()),
                ..Default::default()
            }),
            // A file the node lacks, or holds with other content, is missing.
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
                    server_workspace_root: "/srv/prod-code/ws".into(),
                    seeded: false,
                    files_deleted: 0,
                    missing,
                })
            }
            WireMessage::SyncRequest(req) => {
                let mut held = store.lock().unwrap();
                for file in &req.files {
                    match &file.content {
                        Some(bytes) if behaviour != Behaviour::DropsUploads => {
                            held.insert(file.relative_path.clone(), bytes.clone());
                        }
                        Some(_) => {}
                        None => {
                            held.remove(&file.relative_path);
                        }
                    }
                }
                WireMessage::SyncResponse(SyncResponse {
                    server_workspace_root: "/srv/prod-code/ws".into(),
                    files_updated: req.files.len(),
                    files_deleted: 0,
                    bytes_transferred: 0,
                    duration_ms: 1,
                    workspace_was_fresh: false,
                    stale_paths: vec![],
                })
            }
            WireMessage::ExecRequest(_) if behaviour == Behaviour::RefusesForDisk => {
                WireMessage::ExecExit(exit(None, Some(REFUSAL.into())))
            }
            WireMessage::ExecRequest(_) => {
                let seen = store.lock().unwrap().get("src/lib.rs").cloned().unwrap();
                // A check that rejects the edited `{ 2 }` fails when it runs against it.
                let failed = seen.windows(5).any(|w| w == b"{ 2 }");
                ran.lock().unwrap().push(seen);
                let chunk = ExecChunk {
                    stderr: false,
                    data: Some(b"checked\n".to_vec()),
                };
                framed.send(WireMessage::ExecChunk(chunk)).await.unwrap();
                WireMessage::ExecExit(exit(Some(i32::from(failed)), None))
            }
            WireMessage::Disconnect { .. } => break,
            _ => continue,
        };
        if framed.send(answer).await.is_err() {
            return;
        }
    }
}

fn exit(code: Option<i32>, error: Option<String>) -> ExecExit {
    ExecExit {
        exit_code: code,
        duration_ms: if code.is_some() { 2 } else { 0 },
        server_workspace_root: "/srv/prod-code/ws".into(),
        timed_out: false,
        error,
        usage: None,
        platform: None,
    }
}

fn git(root: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@e"])
        .args(args)
        .current_dir(root)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A committed checkout whose `src/lib.rs` holds `OLD`.
fn checkout() -> (tempfile::TempDir, std::path::PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    git(&root, &["init", "-q"]);
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"m\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(root.join("src/lib.rs"), OLD).unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "base"]);
    (temp, root)
}

/// Rewrites `src/lib.rs` with `content` at the same size and the original mtime, as an editor
/// that restores the stamp would leave it: git's stat check cannot see it.
fn rewrite_in_place(root: &Path, content: &[u8]) {
    let path = root.join("src/lib.rs");
    assert_eq!(
        std::fs::metadata(&path).unwrap().len(),
        content.len() as u64
    );
    std::fs::write(&path, content).unwrap();
    let when = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

/// Both nodes allowed, in the order given: a run starts on the first and may move to the second.
fn listed(nodes: &[SocketAddr]) -> NodePolicy {
    NodePolicy {
        mode: PinMode::Listed,
        endpoints: nodes
            .iter()
            .map(|addr| Endpoint {
                name: addr.to_string(),
                addrs: vec![*addr],
            })
            .collect(),
        source: "test".into(),
    }
}

/// Runs `true` on `addr`: the output streamed, and the command's exit code.
async fn run(addr: SocketAddr, root: &Path) -> anyhow::Result<(String, Option<i32>)> {
    let mut streamed = String::new();
    let outcome = super::run_remote(
        addr,
        root,
        None,
        vec!["true".into()],
        vec![],
        30,
        false,
        |_, data| streamed.push_str(&String::from_utf8_lossy(data)),
    )
    .await?;
    Ok((streamed, outcome.exit.exit_code))
}

/// The fallback holds the copy from an earlier sync; the file is edited afterwards; the run starts
/// on the refusing node, which takes the sync and refuses, and moves to the fallback. The check
/// there must see the edited file, so it fails, as it should.
#[tokio::test]
async fn a_run_moved_by_a_disk_refusal_runs_against_the_edit_made_after_the_fallback_sync() {
    for fresh_fallback in [false, true] {
        let (_temp, root) = checkout();
        let refusing = Node::start(Behaviour::RefusesForDisk).await;
        let fallback = Node::start(Behaviour::Serves).await;
        let policy = listed(&[refusing.addr, fallback.addr]);
        with_root_policy(&root, policy, async {
            // The earlier sync: the fallback receives the original file.
            run(fallback.addr, &root).await.unwrap();
            assert_eq!(fallback.copy().as_deref(), Some(OLD));
            rewrite_in_place(&root, NEW);
            if fresh_fallback {
                crate::sync::cache::PROBED_NODES
                    .lock()
                    .unwrap()
                    .remove(&(root.clone(), fallback.addr.to_string()));
            }
            let (streamed, code) = run(refusing.addr, &root).await.unwrap();
            assert!(streamed.contains("moving to"), "{streamed}");
            assert_eq!(
                fallback.copy().as_deref(),
                Some(NEW),
                "fresh={fresh_fallback}"
            );
            assert_eq!(fallback.last_ran().as_deref(), Some(NEW));
            assert_eq!(code, Some(1), "the check must fail on the edited file");
        })
        .await;
    }
}

/// The fallback's copy is older than its watermark says (it lost the upload): the moved run
/// repairs it before the command starts, so the check runs against the edited file.
#[tokio::test]
async fn a_moved_run_repairs_a_fallback_copy_older_than_its_watermark() {
    let (_temp, root) = checkout();
    let refusing = Node::start(Behaviour::RefusesForDisk).await;
    let fallback = Node::start(Behaviour::Serves).await;
    let policy = listed(&[refusing.addr, fallback.addr]);
    with_root_policy(&root, policy, async {
        rewrite_in_place(&root, NEW);
        run(fallback.addr, &root).await.unwrap();
        assert_eq!(fallback.copy().as_deref(), Some(NEW));
        fallback
            .store
            .lock()
            .unwrap()
            .insert("src/lib.rs".into(), OLD.to_vec());
        let (streamed, code) = run(refusing.addr, &root).await.unwrap();
        assert!(streamed.contains("moving to"), "{streamed}");
        assert_eq!(fallback.last_ran().as_deref(), Some(NEW));
        assert_eq!(code, Some(1), "{streamed}");
    })
    .await;
}

/// A fallback that cannot take the upload is not trusted: the move is refused, the message names
/// the stale mirror, and no command runs on either node.
#[tokio::test]
async fn a_move_to_a_stale_mirror_is_refused_by_name_and_runs_nothing() {
    let (_temp, root) = checkout();
    let refusing = Node::start(Behaviour::RefusesForDisk).await;
    let fallback = Node::start(Behaviour::DropsUploads).await;
    let policy = listed(&[refusing.addr, fallback.addr]);
    with_root_policy(&root, policy, async {
        rewrite_in_place(&root, NEW);
        let err = run(refusing.addr, &root)
            .await
            .expect_err("the move to a stale mirror must be refused");
        let text = format!("{err:#}");
        assert!(text.contains("stale mirror"), "{text}");
        assert!(text.contains(&fallback.addr.to_string()), "{text}");
        assert!(text.contains("src/lib.rs"), "{text}");
        assert!(fallback.last_ran().is_none());
    })
    .await;
}
