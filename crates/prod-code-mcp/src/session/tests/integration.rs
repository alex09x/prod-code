/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{ProdCodeCodec, WireMessage, supported_protocol_versions};
use std::sync::Arc;
use tokio_util::codec::Framed;

use crate::sync::workspace_identity;

use super::super::pool::{
    pool_key, pooled_query, pooled_query_in, pooled_query_with_budget, session_slot,
};
use super::super::types::LspSession;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn opening_a_silent_gateway_has_a_deadline() {
    let ws = prod_code_testkit::Workspace::new(&[("src/lib.rs", "pub fn a() {}\n")]);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hold = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let _socket = socket;
        std::future::pending::<()>().await;
    });
    let result = LspSession::open_with_budget(
        addr,
        &ws.root(),
        None,
        None,
        std::time::Duration::from_millis(100),
    )
    .await;
    let error = result.err().expect("silent peer must time out").to_string();
    assert!(
        error.contains("opening the session") && error.contains("prod-code cluster"),
        "{error}"
    );
    hold.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_incompatible_gateway_selection_is_refused_before_initialize() {
    let ws = prod_code_testkit::Workspace::new(&[("src/lib.rs", "pub fn a() {}\n")]);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let peer = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut framed = Framed::new(socket, ProdCodeCodec::new());
        loop {
            match framed.next().await.unwrap().unwrap() {
                WireMessage::SyncProbeRequest(req) => {
                    framed
                        .send(WireMessage::SyncProbeResponse(
                            prod_code_protocol::SyncProbeResponse {
                                server_workspace_root: req.client_workspace_root,
                                seeded: false,
                                files_deleted: 0,
                                missing: Vec::new(),
                            },
                        ))
                        .await
                        .unwrap();
                }
                WireMessage::HandshakeRequest(req) => {
                    assert_eq!(req.supported_versions, Some(supported_protocol_versions()));
                    framed
                        .send(WireMessage::HandshakeResponse(
                            prod_code_protocol::HandshakeResponse {
                                protocol_version: 2,
                                server_pid: 1,
                                session_id: 1,
                                server_workspace_root: req.client_workspace_root,
                                detected_engine: "rust".to_string(),
                                stale_paths: Vec::new(),
                                engine_age_ms: None,
                                index_gated: false,
                                capabilities: None,
                            },
                        ))
                        .await
                        .unwrap();
                    break;
                }
                other => panic!("unexpected setup message: {other:?}"),
            }
        }
        assert!(
            framed.next().await.is_none(),
            "an incompatible selection must close before initialize"
        );
    });

    let result = LspSession::open_with_budget(
        addr,
        &ws.root(),
        None,
        None,
        std::time::Duration::from_secs(3),
    )
    .await;
    let error = result
        .err()
        .expect("incompatible selection must fail")
        .to_string();
    assert!(
        error.contains("incompatible MCP handshake response"),
        "{error}"
    );
    peer.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_queued_query_times_out_without_discarding_the_owner() {
    let ws = prod_code_testkit::Workspace::new(&[("src/lib.rs", "pub fn a() {}\n")]);
    let gateway = prod_code_testkit::ScriptedGateway::start(|_, _| serde_json::json!([])).await;
    let root = ws.root();
    let file = ws.path("src/lib.rs");
    pooled_query(
        gateway.addr(),
        &root,
        &file,
        "textDocument/documentSymbol",
        serde_json::json!({}),
    )
    .await
    .unwrap();
    let (_, key) = pool_key(gateway.addr(), &root, &file);
    let slot = session_slot(&key).await;
    let held = slot.lock().await;
    assert!(held.is_some());
    let error = pooled_query_with_budget(
        gateway.addr(),
        &root,
        &file,
        "textDocument/documentSymbol",
        serde_json::json!({}),
        std::time::Duration::from_millis(40),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(error.contains("waiting for another query"), "{error}");
    assert!(
        held.is_some(),
        "the queued caller must not invalidate its owner"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_timed_out_query_discards_its_connection_without_replaying_it() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Condvar, Mutex};

    /// A gate the stalled request waits on; opening it (or dropping the guard) releases it.
    struct Gate(Arc<(Mutex<bool>, Condvar)>);
    impl Gate {
        fn open(&self) {
            *self.0.0.lock().unwrap() = true;
            self.0.1.notify_all();
        }
    }
    impl Drop for Gate {
        fn drop(&mut self) {
            self.open();
        }
    }

    let ws = prod_code_testkit::Workspace::new(&[("src/lib.rs", "pub fn a() {}\n")]);
    let slow = Arc::new(AtomicBool::new(false));
    let handshakes = Arc::new(AtomicUsize::new(0));
    let gate = Gate(Arc::new((Mutex::new(false), Condvar::new())));
    let (delay, counted, held) = (
        Arc::clone(&slow),
        Arc::clone(&handshakes),
        Arc::clone(&gate.0),
    );
    let gateway = prod_code_testkit::ScriptedGateway::start(move |method, _| {
        if method == "prod-code/handshake" {
            counted.fetch_add(1, Ordering::SeqCst);
        }
        if method == "textDocument/documentSymbol" && delay.swap(false, Ordering::SeqCst) {
            // Stall until the test releases the gate: never completes inside the budget.
            tokio::task::block_in_place(|| {
                let mut open = held.0.lock().unwrap();
                while !*open {
                    open = held.1.wait(open).unwrap();
                }
            });
        }
        serde_json::json!([])
    })
    .await;
    let root = ws.root();
    let file = ws.path("src/lib.rs");
    pooled_query(
        gateway.addr(),
        &root,
        &file,
        "textDocument/documentSymbol",
        serde_json::json!({}),
    )
    .await
    .unwrap();
    slow.store(true, Ordering::SeqCst);
    let before = gateway.calls();
    let error = pooled_query_with_budget(
        gateway.addr(),
        &root,
        &file,
        "textDocument/documentSymbol",
        serde_json::json!({}),
        std::time::Duration::from_millis(100),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("timeout running textDocument/documentSymbol"),
        "{error}"
    );
    assert_eq!(
        gateway.calls(),
        before + 1,
        "a timeout must not replay the request"
    );
    let (_, key) = pool_key(gateway.addr(), &root, &file);
    assert!(session_slot(&key).await.lock().await.is_none());
    pooled_query(
        gateway.addr(),
        &root,
        &file,
        "textDocument/documentSymbol",
        serde_json::json!({}),
    )
    .await
    .unwrap();
    assert_eq!(
        handshakes.load(Ordering::SeqCst),
        2,
        "the next query reconnects"
    );
    gate.open();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn established_session_migrates_when_placement_is_rebalanced() {
    let ws = prod_code_testkit::Workspace::new(&[("src/lib.rs", "pub fn a() {}\n")]);
    let gateway1 = prod_code_testkit::ScriptedGateway::start(|_, _| serde_json::json!([])).await;
    let gateway2 = prod_code_testkit::ScriptedGateway::start(|_, _| serde_json::json!([])).await;
    let root = ws.root();
    let file = ws.path("src/lib.rs");
    let ws_identity = workspace_identity(&root);
    // A placement file of this test's own: the user's is shared by every test process (#1986).
    let store_dir = tempfile::tempdir().unwrap();
    let store = crate::cluster::PlacementStore::at(store_dir.path().join("placement.json"));

    // Query 1: runs on gateway1
    pooled_query_in(
        &store,
        gateway1.addr(),
        &root,
        &file,
        "textDocument/documentSymbol",
        serde_json::json!({}),
    )
    .await
    .unwrap();
    assert_eq!(gateway1.calls(), 1);
    assert_eq!(gateway2.calls(), 0);

    // Rebalance workspace placement to gateway2
    store.remember(&ws_identity.name, gateway2.addr());

    // Query 2: established session on gateway1 must migrate to gateway2
    pooled_query_in(
        &store,
        gateway1.addr(),
        &root,
        &file,
        "textDocument/documentSymbol",
        serde_json::json!({}),
    )
    .await
    .unwrap();
    assert_eq!(gateway1.calls(), 1);
    assert_eq!(gateway2.calls(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pinned_semantic_query_ignores_remembered_node_outside_pin() {
    let ws = prod_code_testkit::Workspace::new(&[("src/lib.rs", "pub fn a() {}\n")]);
    let pinned = prod_code_testkit::ScriptedGateway::start(|_, _| serde_json::json!([])).await;
    let remembered = prod_code_testkit::ScriptedGateway::start(|_, _| serde_json::json!([])).await;
    let root = ws.root();
    let file = ws.path("src/lib.rs");
    let identity = workspace_identity(&root);
    let store_dir = tempfile::tempdir().unwrap();
    let store = crate::cluster::PlacementStore::at(store_dir.path().join("placement.json"));

    pooled_query_in(
        &store,
        pinned.addr(),
        &root,
        &file,
        "textDocument/documentSymbol",
        serde_json::json!({}),
    )
    .await
    .unwrap();
    store.remember(&identity.name, remembered.addr());

    let policy = crate::cluster::pin::NodePolicy {
        mode: crate::cluster::pin::PinMode::Strict,
        endpoints: vec![crate::cluster::pin::Endpoint {
            name: pinned.addr().to_string(),
            addrs: vec![pinned.addr()],
        }],
        source: "issue-1903-test".to_string(),
    };
    crate::cluster::with_root_policy(
        &root,
        policy,
        pooled_query_in(
            &store,
            pinned.addr(),
            &root,
            &file,
            "textDocument/documentSymbol",
            serde_json::json!({}),
        ),
    )
    .await
    .unwrap();

    assert_eq!(pinned.calls(), 2);
    assert_eq!(remembered.calls(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn established_session_retries_on_mid_session_redirect() {
    let ws = prod_code_testkit::Workspace::new(&[("src/lib.rs", "pub fn a() {}\n")]);
    let gateway2 = prod_code_testkit::ScriptedGateway::start(|_, _| serde_json::json!([])).await;
    let g2_addr = gateway2.addr();

    let gateway1 = prod_code_testkit::ScriptedGateway::start(move |method, _| {
        if method == "textDocument/documentSymbol" {
            serde_json::json!({
                "redirect": g2_addr.to_string(),
                "reason": "congested gateway",
            })
        } else {
            serde_json::json!([])
        }
    })
    .await;

    let root = ws.root();
    let file = ws.path("src/lib.rs");

    let result = pooled_query(
        gateway1.addr(),
        &root,
        &file,
        "textDocument/documentSymbol",
        serde_json::json!({}),
    )
    .await;

    assert!(
        result.is_ok(),
        "query should succeed after following redirect"
    );
    assert_eq!(gateway1.calls(), 1);
    assert_eq!(gateway2.calls(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn validation_handshake_redirects_carry_refused_gateway_history() {
    let ws = prod_code_testkit::Workspace::new(&[("src/lib.rs", "pub fn a() {}\n")]);
    let l1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let l2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let l3 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (a1, a2, a3) = (
        l1.local_addr().unwrap(),
        l2.local_addr().unwrap(),
        l3.local_addr().unwrap(),
    );

    let redirect_peer = |listener: tokio::net::TcpListener, next_addr: std::net::SocketAddr| {
        tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut framed = Framed::new(socket, ProdCodeCodec::new());
            loop {
                match framed.next().await.unwrap().unwrap() {
                    WireMessage::SyncProbeRequest(req) => {
                        framed
                            .send(WireMessage::SyncProbeResponse(
                                prod_code_protocol::SyncProbeResponse {
                                    server_workspace_root: req.client_workspace_root,
                                    seeded: false,
                                    files_deleted: 0,
                                    missing: Vec::new(),
                                },
                            ))
                            .await
                            .unwrap();
                    }
                    WireMessage::HandshakeRequest(req) => {
                        framed
                            .send(WireMessage::Redirect {
                                target_addr: next_addr.to_string(),
                                reason: Some("gateway memory pressure".to_string()),
                            })
                            .await
                            .unwrap();
                        return (req.redirect_count, req.refused_by);
                    }
                    other => panic!("unexpected setup message: {other:?}"),
                }
            }
        })
    };

    let p1 = redirect_peer(l1, a2);
    let p2 = redirect_peer(l2, a3);
    let p3 = tokio::spawn(async move {
        let (socket, _) = l3.accept().await.unwrap();
        let mut framed = Framed::new(socket, ProdCodeCodec::new());
        loop {
            match framed.next().await.unwrap().unwrap() {
                WireMessage::SyncProbeRequest(req) => {
                    framed
                        .send(WireMessage::SyncProbeResponse(
                            prod_code_protocol::SyncProbeResponse {
                                server_workspace_root: req.client_workspace_root,
                                seeded: false,
                                files_deleted: 0,
                                missing: Vec::new(),
                            },
                        ))
                        .await
                        .unwrap();
                }
                WireMessage::HandshakeRequest(req) => {
                    framed
                        .send(WireMessage::Disconnect {
                            reason: "capacity: no memory on final peer".to_string(),
                        })
                        .await
                        .unwrap();
                    return (req.redirect_count, req.refused_by);
                }
                other => panic!("unexpected setup message: {other:?}"),
            }
        }
    });

    let err = LspSession::open_for_validation(a1, &ws.root(), None)
        .await
        .err()
        .expect("final peer refuses handshake")
        .to_string();
    assert!(err.contains("capacity: no memory on final peer"), "{err}");
    assert_eq!(p1.await.unwrap(), (0, Vec::<String>::new()));
    assert_eq!(p2.await.unwrap(), (1, vec![a1.to_string()]));
    assert_eq!(p3.await.unwrap(), (2, vec![a1.to_string(), a2.to_string()]));
}
