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
use tokio::net::TcpListener;

/// The node sent a chunk and stays away: the error names it, the file and how far it got.
#[tokio::test]
async fn a_node_that_stays_away_is_named_with_the_bytes_received() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let node = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut framed = Framed::new(stream, ProdCodeCodec::new());
        while let Some(Ok(message)) = framed.next().await {
            let WireMessage::PullFileRequest(request) = message else {
                continue;
            };
            if request.offset > 0 {
                break; // The listener is closed too: every new connection is refused.
            }
            let answer = PullFileResponse {
                server_workspace_root: "/remote/copy".into(),
                offset: 0,
                total_bytes: 9,
                file: prod_code_protocol::ReadFileResponse {
                    path: request.path,
                    content: Some(b"four".to_vec()),
                    truncated: true,
                    is_executable: None,
                    error: None,
                },
            };
            framed
                .send(WireMessage::PullFileResponse(answer))
                .await
                .unwrap();
        }
    });
    let root = tempfile::tempdir().unwrap();
    let policy = NodePolicy::default();
    let mut transfer = Transfer::open(node, root.path(), &policy, "fixture".into())
        .await
        .unwrap();
    transfer.first_pause = Duration::from_millis(1);
    let lost = transfer
        .file("target/program", |_, error| anyhow::anyhow!("{error}"))
        .await
        .err()
        .expect("the node is gone")
        .to_string();
    for part in [
        "lost the connection",
        &node.to_string(),
        "target/program",
        "after 4 of 9 bytes",
        "nothing was written",
    ] {
        assert!(lost.contains(part), "missing {part}: {lost}");
    }
    assert!(!lost.contains("older than the client"), "{lost}");
}
