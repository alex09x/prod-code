/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The `code_coverage` command through the shared Rust runner rule, and a run against a scripted
//! node that shows the command it was sent.

use super::coverage_argv;
use crate::protocol::McpContentItem;
use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{
    ExecChunk, ExecExit, ProdCodeCodec, SyncProbeResponse, SyncResponse, WireMessage,
};
use serde_json::json;
use std::net::SocketAddr;
use tokio::task::JoinHandle;
use tokio_util::codec::Framed;

fn argv(root: &std::path::Path, args: serde_json::Value) -> anyhow::Result<Vec<String>> {
    coverage_argv(root, &args)
}

fn cargo_project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("prod-code.toml"),
        "[rust]\nrunner = \"cargo\"\n",
    )
    .unwrap();
    dir
}

#[test]
fn mitts_is_the_default_coverage_runner() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert_eq!(
        argv(root, json!({})).unwrap(),
        ["mitts", "llvm-cov", "--lib", "--summary-only"]
    );
    assert_eq!(
        argv(root, json!({ "workspace": true })).unwrap(),
        [
            "mitts",
            "llvm-cov",
            "--workspace",
            "--lib",
            "--summary-only"
        ]
    );
    assert_eq!(
        argv(root, json!({ "package": "a" })).unwrap(),
        ["mitts", "llvm-cov", "-p", "a", "--lib", "--summary-only"]
    );
    assert_eq!(
        argv(root, json!({ "args": ["--html"] })).unwrap(),
        ["mitts", "llvm-cov", "--html"]
    );
}

#[test]
fn cargo_is_opt_in_for_coverage() {
    let dir = cargo_project();
    assert_eq!(
        argv(dir.path(), json!({})).unwrap(),
        ["cargo", "llvm-cov", "--no-report", "--lib"]
    );
    assert_eq!(
        argv(dir.path(), json!({ "args": ["--no-report"] })).unwrap(),
        ["cargo", "llvm-cov", "--no-report"]
    );
}

#[test]
fn an_argument_mitts_lacks_is_refused_with_the_hint() {
    let dir = tempfile::tempdir().unwrap();
    let error = argv(dir.path(), json!({ "args": ["--no-report"] })).unwrap_err();
    assert!(
        format!("{error:#}").contains("[rust] runner = \"cargo\""),
        "{error:#}"
    );
}

async fn gateway() -> (SocketAddr, JoinHandle<Option<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.ok()?;
        let mut framed = Framed::new(socket, ProdCodeCodec::new());
        while let Some(Ok(msg)) = framed.next().await {
            match msg {
                WireMessage::SyncProbeRequest(req) => framed
                    .send(WireMessage::SyncProbeResponse(SyncProbeResponse {
                        server_workspace_root: req.client_workspace_root,
                        seeded: false,
                        files_deleted: 0,
                        missing: vec![],
                    }))
                    .await
                    .unwrap(),
                WireMessage::SyncRequest(req) => framed
                    .send(WireMessage::SyncResponse(SyncResponse {
                        server_workspace_root: req.client_workspace_root,
                        files_updated: 0,
                        files_deleted: 0,
                        bytes_transferred: 0,
                        duration_ms: 0,
                        workspace_was_fresh: false,
                        stale_paths: vec![],
                    }))
                    .await
                    .unwrap(),
                WireMessage::ExecRequest(req) => {
                    framed
                        .send(WireMessage::ExecChunk(ExecChunk {
                            stderr: false,
                            data: Some(b"covered\n".to_vec()),
                        }))
                        .await
                        .unwrap();
                    framed
                        .send(WireMessage::ExecExit(ExecExit {
                            exit_code: Some(0),
                            duration_ms: 5,
                            server_workspace_root: "/srv/ws".into(),
                            timed_out: false,
                            error: None,
                            usage: None,
                            platform: None,
                        }))
                        .await
                        .unwrap();
                    return Some(req.command);
                }
                other => panic!("unexpected request {other:?}"),
            }
        }
        None
    });
    (address, task)
}

#[tokio::test]
async fn the_output_starts_with_the_mitts_command_that_ran() {
    let dir = tempfile::tempdir().unwrap();
    let (address, node) = gateway().await;
    let result = crate::tools::exec_handler::handle_coverage(
        &crate::cluster::PlacementStore::default(),
        address,
        dir.path(),
        &json!({}),
    )
    .await
    .unwrap();
    let McpContentItem::Text { text } = &result.content[0];
    assert!(text.starts_with("$ mitts llvm-cov"), "{text}");
    let sent = node.await.unwrap().expect("the node got the command");
    assert_eq!(sent, ["mitts", "llvm-cov", "--lib", "--summary-only"]);
}

#[tokio::test]
async fn a_refused_argument_sends_no_command() {
    let dir = tempfile::tempdir().unwrap();
    let (address, node) = gateway().await;
    let error = crate::tools::exec_handler::handle_coverage(
        &crate::cluster::PlacementStore::default(),
        address,
        dir.path(),
        &json!({ "args": ["--no-report"] }),
    )
    .await
    .unwrap_err();
    assert!(
        format!("{error:#}").contains("[rust] runner = \"cargo\""),
        "{error:#}"
    );
    // No connection is made, so the node never sees a request: stop it and check.
    node.abort();
    assert!(node.await.is_err());
}
