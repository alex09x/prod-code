/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! #2401: a pull whose connection ends in the middle of a file goes on over a new connection.

use futures_util::{SinkExt, StreamExt};
use prod_code_mcp::cluster::PlacementStore;
use prod_code_protocol::{
    PULL_CHUNK_BYTES, ProdCodeCodec, PullFileResponse, ReadFileResponse, WireMessage,
};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tokio_util::codec::Framed;

const COPY: &str = "/remote/copy";

/// What one connection of the node does: the text of the file it has, and after how many chunks
/// it closes the connection without an answer.
struct Connection {
    copy: &'static str,
    content: Vec<u8>,
    closes_after: usize,
}

/// A node that takes one connection after another, and the offsets it was asked for.
async fn node(connections: Vec<Connection>) -> (SocketAddr, Arc<Mutex<Vec<u64>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let offsets = Arc::clone(&asked);
    tokio::spawn(async move {
        for connection in connections {
            let (stream, _) = listener.accept().await.unwrap();
            let mut framed = Framed::new(stream, ProdCodeCodec::new());
            let mut sent = 0;
            while let Some(Ok(message)) = framed.next().await {
                let WireMessage::PullFileRequest(request) = message else {
                    continue;
                };
                offsets.lock().unwrap().push(request.offset);
                if sent == connection.closes_after {
                    break;
                }
                sent += 1;
                let from = (request.offset as usize).min(connection.content.len());
                let to = (from + PULL_CHUNK_BYTES as usize).min(connection.content.len());
                let answer = PullFileResponse {
                    server_workspace_root: connection.copy.into(),
                    offset: request.offset,
                    total_bytes: connection.content.len() as u64,
                    file: ReadFileResponse {
                        path: request.path,
                        content: Some(connection.content[from..to].to_vec()),
                        truncated: to < connection.content.len(),
                        is_executable: Some(true),
                        error: None,
                    },
                };
                let _ = framed.send(WireMessage::PullFileResponse(answer)).await;
            }
        }
    });
    (address, asked)
}

/// Pulls `target/release/program` into a checkout that has an older one.
async fn pull(node: SocketAddr) -> anyhow::Result<Vec<u8>> {
    let root = tempfile::tempdir().unwrap();
    let store = PlacementStore::at(root.path().join("placement.json"));
    let checkout = root.path().join("checkout");
    std::fs::create_dir(&checkout).unwrap();
    let name = PathBuf::from("target/release/program");
    std::fs::create_dir_all(checkout.join("target/release")).unwrap();
    std::fs::write(checkout.join(&name), "the older one").unwrap();
    let outcome = prod_code_mcp::sync::pull_remote_files_from(
        &store,
        node,
        &checkout,
        std::slice::from_ref(&name),
    )
    .await;
    let there = std::fs::read(checkout.join(&name)).unwrap();
    match outcome {
        Ok(_) => Ok(there),
        Err(error) => {
            assert_eq!(there, b"the older one", "a failed pull writes nothing");
            Err(error)
        }
    }
}

/// Two and a half chunks, each filled with a byte of its own.
fn program(first: u8) -> Vec<u8> {
    let chunk = PULL_CHUNK_BYTES as usize;
    (0..chunk * 5 / 2)
        .map(|index| first + (index / chunk) as u8)
        .collect()
}

#[tokio::test]
async fn a_pull_goes_on_from_the_bytes_it_has() {
    let content = program(1);
    let (address, asked) = node(vec![
        Connection {
            copy: COPY,
            content: content.clone(),
            closes_after: 1,
        },
        Connection {
            copy: COPY,
            content: content.clone(),
            closes_after: 9,
        },
    ])
    .await;
    assert!(pull(address).await.unwrap() == content, "other bytes");
    let chunk = PULL_CHUNK_BYTES;
    // The second chunk was asked for on both connections, the first one once.
    assert_eq!(*asked.lock().unwrap(), [0, chunk, chunk, 2 * chunk]);
}

#[tokio::test]
async fn a_file_built_again_meanwhile_is_read_from_its_start() {
    let mut rebuilt = program(10);
    rebuilt.push(7);
    let (address, asked) = node(vec![
        Connection {
            copy: COPY,
            content: program(1),
            closes_after: 1,
        },
        Connection {
            copy: COPY,
            content: rebuilt.clone(),
            closes_after: 9,
        },
    ])
    .await;
    assert!(pull(address).await.unwrap() == rebuilt, "mixed bytes");
    let chunk = PULL_CHUNK_BYTES;
    assert_eq!(
        *asked.lock().unwrap(),
        [0, chunk, chunk, 0, chunk, 2 * chunk]
    );
}

/// The bytes received before a pull fails never replace the local file.
#[tokio::test]
async fn a_pull_that_fails_after_a_part_leaves_the_local_file_alone() {
    let (address, asked) = node(vec![
        Connection {
            copy: COPY,
            content: program(1),
            closes_after: 1,
        },
        Connection {
            copy: "/remote/another-copy",
            content: program(1),
            closes_after: 9,
        },
    ])
    .await;
    let error = pull(address).await.unwrap_err().to_string();
    assert!(error.contains("copy or offset changed"), "{error}");
    assert_eq!(
        *asked.lock().unwrap(),
        [0, PULL_CHUNK_BYTES, PULL_CHUNK_BYTES]
    );
}

/// Only a node that answered nothing may be too old for artifacts.
#[tokio::test]
async fn the_error_blames_an_old_gateway_only_when_it_never_answered() {
    let (address, asked) = node(vec![Connection {
        copy: COPY,
        content: program(1),
        closes_after: 0,
    }])
    .await;
    let silent = pull(address).await.unwrap_err().to_string();
    assert!(
        silent.contains("A gateway older than the client"),
        "{silent}"
    );
    assert_eq!(asked.lock().unwrap().len(), 1);
}
