/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `code_impact` on a Rust change when the selected node cannot launch its Rust server: the
//! analysis is marked incomplete and its reason names the capability and the way out.

use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{ProdCodeCodec, WireMessage};
use tokio_util::codec::Framed;

use crate::impact::analyze::analyze;
use crate::impact::types::Gap;

/// A gateway that syncs and then refuses the session the way a node without `ridx` does.
async fn gateway_without_ridx() -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut framed = Framed::new(socket, ProdCodeCodec::new());
                while let Some(Ok(message)) = framed.next().await {
                    let reply = match message {
                        WireMessage::SyncProbeRequest(req) => {
                            WireMessage::SyncProbeResponse(prod_code_protocol::SyncProbeResponse {
                                server_workspace_root: req.client_workspace_root,
                                seeded: false,
                                files_deleted: 0,
                                missing: Vec::new(),
                            })
                        }
                        WireMessage::HandshakeRequest(_) => WireMessage::Disconnect {
                            reason: "the Rust intelligence server did not start: spawn `ridx`: \
                                No such file or directory (os error 2)"
                                .to_string(),
                        },
                        _ => continue,
                    };
                    if framed.send(reply).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    addr
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rust_change_on_a_node_without_ridx_is_incomplete_and_says_how_to_get_a_working_node() {
    let ws = prod_code_testkit::Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("src/lib.rs", "pub fn a() -> u32 {\n    1\n}\n"),
    ]);
    let root = ws.root();
    std::fs::write(root.join("src/lib.rs"), "pub fn a() -> u32 {\n    2\n}\n").unwrap();

    let addr = gateway_without_ridx().await;
    let report = analyze(addr, &root, None, 2)
        .await
        .expect("the analysis reports its gap instead of failing outright");

    let gap = report
        .incomplete
        .iter()
        .find(|gap| matches!(gap, Gap::Symbols { file, .. } if file == "src/lib.rs"))
        .unwrap_or_else(|| panic!("a symbols gap for the Rust file: {:?}", report.incomplete));
    let described = gap.describe();
    assert!(
        described.contains("Rust capability is unavailable") && described.contains("ridx"),
        "{described}"
    );
    assert!(
        described.contains("pin a node") && described.contains("--rust-server rust-analyzer"),
        "{described}"
    );
    let reason = report
        .full_suite_reason()
        .expect("an incomplete analysis never trusts the selection");
    assert!(
        reason.starts_with("the analysis is incomplete:")
            && reason.contains("Rust capability is unavailable"),
        "{reason}"
    );
    assert!(report.render().contains("incomplete analysis"));
}
