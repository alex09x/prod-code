/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A connection that confirmed a node pin marks the copy its requests name; a connection without
//! a pin removes the marker again.

use crate::*;
use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{FileDelta, FileStamp, NodePinRequest, SyncProbeRequest, SyncRequest};
use std::path::PathBuf;
use std::sync::Arc;

const ROOT: &str = "/tmp/pin-marker-checkout";
const BASE: &str = "pin-marker-checkout";

/// One connection to a gateway over `storage`, which several connections share in turn.
async fn connect(storage: &std::path::Path) -> Framed<tokio::net::TcpStream, ProdCodeCodec> {
    let state = Arc::new(ServerState::new(storage.to_path_buf()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    tokio::spawn(async move {
        let (socket, peer) = listener.accept().await.unwrap();
        crate::session::client_handler::handle_client(socket, peer, state).await
    });
    Framed::new(client, ProdCodeCodec::new())
}

async fn ask(
    client: &mut Framed<tokio::net::TcpStream, ProdCodeCodec>,
    msg: WireMessage,
) -> WireMessage {
    client.send(msg).await.unwrap();
    loop {
        let frame = tokio::time::timeout(std::time::Duration::from_secs(30), client.next())
            .await
            .expect("an answer")
            .expect("the connection stays open")
            .expect("a frame");
        if !matches!(frame, WireMessage::Pong) {
            return frame;
        }
    }
}

async fn pin(client: &mut Framed<tokio::net::TcpStream, ProdCodeCodec>) {
    let request = NodePinRequest {
        endpoint: "build.example:9400".to_string(),
        ..Default::default()
    };
    match ask(client, WireMessage::NodePinRequest(request)).await {
        WireMessage::NodePinResponse(answer) => assert!(answer.accepted, "{answer:?}"),
        other => panic!("unexpected answer {other:?}"),
    }
}

fn sync_request() -> SyncRequest {
    SyncRequest {
        client_workspace_root: ROOT.to_string(),
        symlinks: None,
        files: vec![FileDelta {
            relative_path: "src/lib.rs".to_string(),
            content: Some(b"fn a() {}".to_vec()),
            is_executable: false,
        }],
        clean_others: false,
        base_workspace_name: Some(BASE.to_string()),
    }
}

fn probe_request() -> SyncProbeRequest {
    SyncProbeRequest {
        client_workspace_root: ROOT.to_string(),
        base_workspace_name: Some(BASE.to_string()),
        seed_from: None,
        files: vec![FileStamp {
            relative_path: "src/lib.rs".to_string(),
            size: 9,
            hash: content_hash(b"fn a() {}"),
            is_executable: None,
        }],
    }
}

fn copy_of(storage: &std::path::Path) -> PathBuf {
    workspace::server_workspace_path(storage, ROOT, Some(BASE))
}

#[tokio::test]
async fn a_pinned_sync_marks_the_copy_and_a_later_unpinned_one_unmarks_it() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path();
    let copy = copy_of(storage);

    // The sync creates the copy: it is marked once the files are in.
    let mut pinned = connect(storage).await;
    pin(&mut pinned).await;
    let answer = ask(&mut pinned, WireMessage::SyncRequest(sync_request())).await;
    assert!(matches!(answer, WireMessage::SyncResponse(_)), "{answer:?}");
    assert!(copy.join("src/lib.rs").is_file());
    assert!(workspace::is_pinned(&copy), "a pinned sync marks the copy");

    // A probe on a pinned connection keeps it.
    let answer = ask(&mut pinned, WireMessage::SyncProbeRequest(probe_request())).await;
    assert!(
        matches!(answer, WireMessage::SyncProbeResponse(_)),
        "{answer:?}"
    );
    assert!(workspace::is_pinned(&copy));

    // A connection that never pinned removes the marker.
    let mut plain = connect(storage).await;
    let answer = ask(&mut plain, WireMessage::SyncProbeRequest(probe_request())).await;
    assert!(
        matches!(answer, WireMessage::SyncProbeResponse(_)),
        "{answer:?}"
    );
    assert!(!workspace::is_pinned(&copy), "an unpinned probe unmarks");

    // And a pinned sync marks it again.
    let mut again = connect(storage).await;
    pin(&mut again).await;
    ask(&mut again, WireMessage::SyncRequest(sync_request())).await;
    assert!(workspace::is_pinned(&copy));
    let mut plain = connect(storage).await;
    ask(&mut plain, WireMessage::SyncRequest(sync_request())).await;
    assert!(!workspace::is_pinned(&copy), "an unpinned sync unmarks");
}
