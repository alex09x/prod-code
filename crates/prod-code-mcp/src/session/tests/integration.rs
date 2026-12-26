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

mod timeout;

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

/// A question that the gateway sends elsewhere in the middle of a session goes on there, also
/// when the node cannot be remembered. It is remembered for the checkout, for a linked worktree
/// under the name of its origin.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn established_session_retries_on_mid_session_redirect() {
    let store_dir = tempfile::tempdir().unwrap();
    let store = crate::cluster::PlacementStore::at(store_dir.path().join("placement.json"));
    for (linked, own_name) in [(false, false), (true, false), (false, true)] {
        let (name, node) = follow_a_redirect(linked, own_name, &store).await;
        assert_eq!(store.remembered(&name), Some(node), "linked: {linked}");
    }
    follow_a_redirect(false, false, &crate::cluster::PlacementStore::default()).await;
}

/// With `own_name` the first node is remembered for the language of the checkout as well, as when
/// the one of the checkout did not answer once.
async fn follow_a_redirect(
    linked: bool,
    own_name: bool,
    store: &crate::cluster::PlacementStore,
) -> (String, std::net::SocketAddr) {
    let ws = prod_code_testkit::Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"shop\"\nversion = \"0.1.0\"\n",
        ),
        ("src/lib.rs", "pub fn a() {}\n"),
    ]);
    let linked_dir = tempfile::tempdir().unwrap();
    let mut root = ws.root();
    if linked {
        let git = std::process::Command::new("git")
            .args(["worktree", "add", "-q", "--detach"])
            .arg(linked_dir.path().join("linked"))
            .current_dir(&root)
            .status();
        assert!(git.unwrap().success(), "git worktree add");
        root = std::fs::canonicalize(linked_dir.path().join("linked")).unwrap();
    }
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

    let file = root.join("src/lib.rs");
    let identity = workspace_identity(&root);
    assert_eq!(identity.base.is_some(), linked);
    if own_name {
        store.remember(&format!("{}#rust", identity.name), gateway1.addr());
    }

    for asked in 1..=2 {
        let result = pooled_query_in(
            store,
            gateway1.addr(),
            &root,
            &file,
            "textDocument/documentSymbol",
            serde_json::json!({}),
        )
        .await;
        if let Err(error) = &result {
            panic!(
                "query should succeed after following redirect: {error:?} (gateway1={}, gateway2={})",
                gateway1.addr(),
                gateway2.addr()
            );
        }
        // The second question goes to the new node at once.
        assert_eq!((gateway1.calls(), gateway2.calls()), (1, asked));
    }
    (identity.base.unwrap_or(identity.name), g2_addr)
}

/// A store in a folder of its own, a checkout with `files` and the name it is remembered under.
fn remembering(
    files: &[(&str, &str)],
) -> (
    tempfile::TempDir,
    crate::cluster::PlacementStore,
    prod_code_testkit::Workspace,
    String,
) {
    let dir = tempfile::tempdir().unwrap();
    let store = crate::cluster::PlacementStore::at(dir.path().join("placement.json"));
    let ws = prod_code_testkit::Workspace::new(files);
    let name = workspace_identity(&ws.root()).name;
    (dir, store, ws, name)
}

const CRATE: [(&str, &str); 2] = [
    (
        "Cargo.toml",
        "[package]\nname = \"shop\"\nversion = \"0.1.0\"\n",
    ),
    ("src/lib.rs", "pub fn a() {}\n"),
];

async fn outline(
    store: &crate::cluster::PlacementStore,
    remote: std::net::SocketAddr,
    root: &std::path::Path,
    file: &str,
) -> anyhow::Result<serde_json::Value> {
    let method = "textDocument/documentSymbol";
    let params = serde_json::json!({});
    pooled_query_in(store, remote, root, &root.join(file), method, params).await
}

/// A node short of memory sends its sessions elsewhere while they ask nothing. When a file has
/// changed since, the sync before the next question reads that. A pinned checkout stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_idle_session_that_was_sent_elsewhere_goes_on_there() {
    for is_pinned in [false, true] {
        send_an_idle_session_elsewhere(is_pinned).await;
    }
}

async fn send_an_idle_session_elsewhere(is_pinned: bool) {
    let (_dir, store, ws, name) = remembering(&CRATE);
    let root = ws.root();
    let there = prod_code_testkit::ScriptedGateway::start(|_, _| serde_json::json!([])).await;
    let node = there.addr();
    let here = prod_code_testkit::ScriptedGateway::start(move |method, _| {
        let nothing = serde_json::json!([]);
        match method {
            "textDocument/documentSymbol" => {
                prod_code_testkit::answers::then_redirect(nothing, node)
            }
            _ => nothing,
        }
    })
    .await;
    let policy = is_pinned.then(|| crate::cluster::pin::NodePolicy {
        mode: crate::cluster::pin::PinMode::Listed,
        endpoints: vec![crate::cluster::pin::Endpoint {
            name: here.addr().to_string(),
            addrs: vec![here.addr()],
        }],
        source: "test".to_string(),
    });
    let ask = || async {
        let question = outline(&store, here.addr(), &root, "src/lib.rs");
        match policy.clone() {
            Some(policy) => crate::cluster::with_root_policy(&root, policy, question).await,
            None => question.await,
        }
    };
    ask().await.unwrap();
    let before = crate::watch::current_generation(&root);
    ws.write("src/lib.rs", "pub fn changed() {}\n");
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while crate::watch::current_generation(&root) == before {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the change is seen");
    ask().await.unwrap();
    let asked = (here.calls(), there.calls());
    assert_eq!(asked, if is_pinned { (2, 0) } else { (1, 1) });
    assert_eq!(store.remembered(&name), (!is_pinned).then_some(node));
}

/// The cluster has addresses that not every client can reach. The node that sent the question
/// away answers it when it comes back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_question_comes_back_from_a_node_that_cannot_be_reached() {
    let (_dir, store, ws, _) = remembering(&CRATE);
    let (nowhere, _port) = crate::cluster::refusing::address();
    let first = std::sync::atomic::AtomicBool::new(true);
    let gateway = prod_code_testkit::ScriptedGateway::start(move |method, _| {
        let is_question = method == "textDocument/documentSymbol";
        if is_question && first.swap(false, std::sync::atomic::Ordering::SeqCst) {
            return serde_json::json!({ "redirect": nowhere.to_string() });
        }
        serde_json::json!([])
    })
    .await;
    outline(&store, gateway.addr(), &ws.root(), "src/lib.rs")
        .await
        .unwrap();
    assert_eq!(gateway.calls(), 2);
    assert_eq!(store.names(), [""; 0]);
}

/// The last command of a project one folder down, `npm ci` say, was placed for itself, and only
/// that node has what it installed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_is_asked_about_on_its_own_node() {
    let (_dir, store, ws, name) = remembering(&[
        ("web/package.json", "{ \"name\": \"web\" }\n"),
        ("web/src/app.ts", "export const a = 1;\n"),
    ]);
    let checkout = prod_code_testkit::ScriptedGateway::start(|_, _| serde_json::json!([])).await;
    let project = prod_code_testkit::ScriptedGateway::start(|_, _| serde_json::json!([])).await;
    store.remember(&name, checkout.addr());
    store.remember(&format!("{name}#typescript"), project.addr());
    outline(&store, checkout.addr(), &ws.root(), "web/src/app.ts")
        .await
        .unwrap();
    assert_eq!((checkout.calls(), project.calls()), (0, 1));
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
