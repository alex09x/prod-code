/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `prod-code status` lists each loaded workspace with its index state.

use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{IndexPhase, ProdCodeCodec, StatusResponse, WireMessage, WorkspaceIndex};
use tokio_util::codec::Framed;

async fn node(indexes: Vec<WorkspaceIndex>) -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let indexes = indexes.clone();
            tokio::spawn(async move {
                let mut framed = Framed::new(socket, ProdCodeCodec::new());
                while let Some(Ok(message)) = framed.next().await {
                    let response = match message {
                        WireMessage::StatusRequest => WireMessage::StatusResponse(StatusResponse {
                            detected_engines: vec!["rust".into()],
                            cpu_count: Some(4),
                            loaded_workspaces: indexes.len(),
                            workspace_indexes: indexes.clone(),
                            ..Default::default()
                        }),
                        WireMessage::Disconnect { .. } => break,
                        _ => continue,
                    };
                    if framed.send(response).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    address
}

async fn status_output(address: std::net::SocketAddr) -> String {
    let root = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname='demo'\nversion='0.1.0'\n",
    )
    .unwrap();
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args(["--remote", &address.to_string(), "status"])
        .env_remove("PROD_CODE_REMOTE")
        .env("HOME", home.path())
        .current_dir(root.path())
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// A worktree whose root has no build running reads `idle, no build running`; a failed one
/// carries its error, and nothing but the directory name of a workspace is printed.
#[tokio::test]
async fn status_lists_the_index_state_of_each_loaded_workspace() {
    let address = node(vec![
        WorkspaceIndex::new("shop", IndexPhase::Built),
        WorkspaceIndex::new("shop--wt-1a2b", IndexPhase::Idle),
        WorkspaceIndex::failed("shop--wt-9", "cannot read /srv/ws/shop--wt-9/Cargo.toml"),
    ])
    .await;
    let out = status_output(address).await;
    for line in [
        "  • shop: built",
        "  • shop--wt-1a2b: idle, no build running",
        "  • shop--wt-9: failed: cannot read Cargo.toml",
    ] {
        assert!(out.contains(line), "{line}\n{out}");
    }
    assert!(!out.contains("/srv"), "{out}");
}

/// A gateway that reports no index states prints no extra lines.
#[tokio::test]
async fn status_without_index_states_prints_none() {
    let out = status_output(node(Vec::new()).await).await;
    assert!(
        out.contains("Loaded Workspaces: 0\nQueries Handled"),
        "{out}"
    );
}
