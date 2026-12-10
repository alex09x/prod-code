/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Two checkouts with the same folder name under different parents must get separate node
//! copies, so that what one of them writes never lands in the other's copy.

use futures_util::{SinkExt, StreamExt};
use prod_code_mcp::sync::{push_workspace_sync, workspace_identity};
use prod_code_protocol::{ProdCodeCodec, SyncProbeResponse, SyncResponse, WireMessage};
use std::path::{Path, PathBuf};
use tokio::net::TcpListener;
use tokio_util::codec::Framed;

/// A gateway that keeps one copy per workspace name under `storage`, as a node does.
async fn gateway(storage: PathBuf) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let storage = storage.clone();
            tokio::spawn(async move {
                let mut framed = Framed::new(socket, ProdCodeCodec::new());
                while let Some(Ok(msg)) = framed.next().await {
                    let reply = match msg {
                        WireMessage::SyncProbeRequest(req) => {
                            let copy = storage.join(req.base_workspace_name.unwrap());
                            std::fs::create_dir_all(&copy).unwrap();
                            WireMessage::SyncProbeResponse(SyncProbeResponse {
                                server_workspace_root: copy.to_string_lossy().into_owned(),
                                seeded: false,
                                files_deleted: 0,
                                missing: req.files.into_iter().map(|f| f.relative_path).collect(),
                            })
                        }
                        WireMessage::SyncRequest(req) => {
                            let copy = storage.join(req.base_workspace_name.unwrap());
                            for file in &req.files {
                                let path = copy.join(&file.relative_path);
                                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                                if let Some(content) = &file.content {
                                    std::fs::write(path, content).unwrap();
                                }
                            }
                            WireMessage::SyncResponse(SyncResponse {
                                server_workspace_root: copy.to_string_lossy().into_owned(),
                                files_updated: req.files.len(),
                                files_deleted: 0,
                                bytes_transferred: 0,
                                duration_ms: 0,
                                workspace_was_fresh: false,
                                stale_paths: Vec::new(),
                            })
                        }
                        _ => continue,
                    };
                    let _ = framed.send(reply).await;
                }
            });
        }
    });
    addr
}

fn checkout(root: &Path, body: &str) {
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"tree\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(root.join("src/lib.rs"), body).unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(root)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    };
    assert!(git(&["init", "-q"]));
    assert!(git(&["add", "-A"]));
    assert!(git(&[
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "user.name=test",
        "commit",
        "-qm",
        "init"
    ]));
}

async fn sync(addr: std::net::SocketAddr, root: &Path) {
    let stream = prod_code_protocol::transport::connect(addr).await.unwrap();
    let mut framed = Framed::new(stream, ProdCodeCodec::new());
    push_workspace_sync(&mut framed, root, &workspace_identity(root), None)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_write_back_from_one_checkout_never_reaches_a_same_named_one() {
    let temp = tempfile::tempdir().unwrap();
    let a = temp.path().join("a/tree");
    let b = temp.path().join("b/tree");
    checkout(&a, "pub fn from_a() {}\n");
    checkout(&b, "pub fn from_b() {}\n");
    let storage = temp.path().join("storage");
    let addr = gateway(storage.clone()).await;

    let name_a = workspace_identity(&a).name;
    let name_b = workspace_identity(&b).name;
    assert_ne!(name_a, name_b);

    sync(addr, &b).await;
    sync(addr, &a).await;
    // Checkout A changes its file and writes it back to its node copy.
    std::fs::write(a.join("src/lib.rs"), "pub fn changed_in_a() {}\n").unwrap();
    sync(addr, &a).await;

    let read = |name: &str| std::fs::read_to_string(storage.join(name).join("src/lib.rs"));
    assert_eq!(read(&name_a).unwrap(), "pub fn changed_in_a() {}\n");
    assert_eq!(read(&name_b).unwrap(), "pub fn from_b() {}\n");
    assert!(
        !storage.join("tree").exists(),
        "no copy is named by the bare folder name"
    );
}
