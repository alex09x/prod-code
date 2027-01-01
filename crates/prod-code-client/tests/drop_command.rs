/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `prod-code drop` against fake gateways on local ports: every node of the cluster the seeds
//! lead to is asked, nothing but the gossip question and the drop is sent, and the target need
//! not exist.

use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{
    ClusterResponse, DropOutcome, DropWorkspaceRequest, DropWorkspaceResponse, PeerInfo,
    ProdCodeCodec, StatusResponse, WireMessage,
};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_util::codec::Framed;

#[derive(Clone)]
enum Behavior {
    Answer(DropOutcome, u64),
    Silent,
}

struct Node {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<String>>>,
    requests: Arc<Mutex<Vec<DropWorkspaceRequest>>>,
    /// The other nodes this one names when asked for the cluster.
    peers: Arc<Mutex<Vec<SocketAddr>>>,
}

/// The cluster as the node at `this` tells it: itself and its peers, all alive.
fn gossip_view(this: SocketAddr, peers: &[SocketAddr]) -> ClusterResponse {
    let member = |addr: &SocketAddr| PeerInfo {
        addr: addr.to_string(),
        status: StatusResponse::default(),
        workspaces: Vec::new(),
        last_seen_secs: 0,
        alive: true,
    };
    ClusterResponse {
        this_node: this.to_string(),
        nodes: std::iter::once(&this).chain(peers).map(member).collect(),
    }
}

impl Node {
    async fn start(behavior: Behavior) -> Node {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let peers = Arc::new(Mutex::new(Vec::new()));
        let (task_seen, task_requests) = (Arc::clone(&seen), Arc::clone(&requests));
        let task_peers = Arc::clone(&peers);
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let (behavior, seen, requests, peers) = (
                    behavior.clone(),
                    Arc::clone(&task_seen),
                    Arc::clone(&task_requests),
                    Arc::clone(&task_peers),
                );
                tokio::spawn(async move {
                    let mut framed = Framed::new(socket, ProdCodeCodec::new());
                    while let Some(Ok(message)) = framed.next().await {
                        if let WireMessage::Auth(token) = &message {
                            assert_eq!(token.0, format!("test-{}", std::process::id()));
                            continue;
                        }
                        let name: String = format!("{message:?}")
                            .chars()
                            .take_while(|c| c.is_alphanumeric())
                            .collect();
                        seen.lock().unwrap().push(name);
                        // The gossip question is answered as every gateway, old or new, does.
                        let request = match message {
                            WireMessage::ClusterRequest => {
                                let known = peers.lock().unwrap().clone();
                                let view = gossip_view(addr, &known);
                                let _ = framed.send(WireMessage::ClusterResponse(view)).await;
                                continue;
                            }
                            WireMessage::DropWorkspaceRequest(request) => request,
                            _ => return,
                        };
                        requests.lock().unwrap().push(request);
                        match behavior {
                            Behavior::Answer(outcome, bytes_freed) => {
                                let answer = DropWorkspaceResponse {
                                    outcome,
                                    bytes_freed,
                                    reason: None,
                                };
                                let _ = framed
                                    .send(WireMessage::DropWorkspaceResponse(answer))
                                    .await;
                            }
                            Behavior::Silent => {
                                tokio::time::sleep(Duration::from_secs(300)).await;
                            }
                        }
                    }
                });
            }
        });
        Node {
            addr,
            seen,
            requests,
            peers,
        }
    }

    /// Makes this node name `others` in its gossip view.
    fn knows(&self, others: &[&Node]) {
        *self.peers.lock().unwrap() = others.iter().map(|node| node.addr).collect();
    }

    fn drops(&self) -> Vec<DropWorkspaceRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn frames(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }

    /// Every frame that is neither the drop nor the gossip question that finds the cluster: a
    /// handshake, sync, probe, placement or pin frame would show here.
    fn strangers(&self) -> Vec<String> {
        let seen = self.seen.lock().unwrap();
        seen.iter()
            .filter(|n| !matches!(n.as_str(), "DropWorkspaceRequest" | "ClusterRequest"))
            .cloned()
            .collect()
    }
}

fn remotes(nodes: &[&Node]) -> String {
    nodes
        .iter()
        .map(|n| n.addr.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

async fn drop_cli(home: &Path, args: &[&str], envs: &[(&str, String)]) -> std::process::Output {
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"));
    command
        .args(args)
        .env("HOME", home)
        .env_remove("PROD_CODE_PIN_NODE")
        .env_remove("PROD_CODE_REMOTE")
        .env_remove("PROD_CODE_CLUSTER")
        .env_remove("PROD_CODE_SEEDS")
        // Only the fixture's TCP seeds and their gossip belong to this test.
        // Real gateways on the LAN must not participate in a drop.
        .env_remove("PROD_CODE_AUTH_TOKEN_FILE")
        .env(
            "PROD_CODE_AUTH_TOKEN",
            format!("test-{}", std::process::id()),
        )
        .current_dir(home)
        .kill_on_drop(true);
    for (key, value) in envs {
        command.env(key, value);
    }
    tokio::time::timeout(Duration::from_secs(90), command.output())
        .await
        .expect("the CLI must finish")
        .unwrap()
}

fn out(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn err(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// How many result lines name `node`; one is expected for every node asked.
fn lines_of(text: &str, node: &Node) -> usize {
    let prefix = format!("{}: ", node.addr);
    text.lines().filter(|l| l.starts_with(&prefix)).count()
}

/// Dropping a deleted checkout contacts each explicitly selected worker once.
#[tokio::test]
async fn drop_of_a_deleted_path_reaches_every_registered_worker() {
    let home = tempfile::tempdir().unwrap();
    let checkout = home.path().join("gone");
    std::fs::create_dir_all(&checkout).unwrap();
    let key = prod_code_mcp::sync::workspace_identity(&checkout).name;
    std::fs::remove_dir_all(&checkout).unwrap();

    let seed = Node::start(Behavior::Answer(DropOutcome::Removed, 5 << 20)).await;
    let b = Node::start(Behavior::Answer(DropOutcome::NotFound, 0)).await;
    let c = Node::start(Behavior::Answer(DropOutcome::Removed, 1024)).await;
    seed.knows(&[&b, &c]);
    let output = drop_cli(
        home.path(),
        &[
            "-r",
            &remotes(&[&seed, &b, &c]),
            "drop",
            "--path",
            checkout.to_str().unwrap(),
        ],
        &[],
    )
    .await;
    assert_eq!(output.status.code(), Some(0), "{}", err(&output));
    let text = out(&output);
    assert!(
        text.contains(&format!("{}: removed, apparent size 5.0 MB", seed.addr)),
        "{text}"
    );
    assert!(
        text.contains(&format!("{}: no such copy", b.addr)),
        "{text}"
    );
    assert!(
        text.contains(&format!("{}: removed, apparent size 1.0 KB", c.addr)),
        "{text}"
    );
    assert!(
        !seed.frames().contains(&"ClusterRequest".to_string()),
        "a drop must not expand the set through gossip: {:?}",
        seed.frames()
    );
    for node in [&seed, &b, &c] {
        assert_eq!(lines_of(&text, node), 1, "{text}");
        let drops = node.drops();
        assert_eq!(drops.len(), 1, "{}", node.addr);
        assert_eq!(drops[0].key, key, "the deleted path has its live key");
        assert!(node.strangers().is_empty(), "{:?}", node.strangers());
    }
}

/// Nodes listed with `--remote` are each asked once, also when a seed's gossip names them again.
#[tokio::test]
async fn drop_asks_every_listed_node_once() {
    let home = tempfile::tempdir().unwrap();
    let a = Node::start(Behavior::Answer(DropOutcome::Removed, 5 << 20)).await;
    let b = Node::start(Behavior::Answer(DropOutcome::NotFound, 0)).await;
    let c = Node::start(Behavior::Answer(DropOutcome::Removed, 1024)).await;
    a.knows(&[&b, &c]);
    let list = remotes(&[&a, &b, &c]);
    let output = drop_cli(home.path(), &["-r", &list, "drop", "app--0123abcd"], &[]).await;
    assert_eq!(output.status.code(), Some(0), "{}", err(&output));
    let text = out(&output);
    for node in [&a, &b, &c] {
        assert_eq!(lines_of(&text, node), 1, "{text}");
        assert_eq!(node.drops().len(), 1, "{}", node.addr);
        assert!(node.strangers().is_empty(), "{:?}", node.strangers());
    }
}

#[tokio::test]
async fn drop_sends_a_key_unchanged_and_refuses_a_stranger_before_any_connection() {
    let home = tempfile::tempdir().unwrap();
    let node = Node::start(Behavior::Answer(DropOutcome::Removed, 1)).await;
    let list = remotes(&[&node]);

    let output = drop_cli(home.path(), &["-r", &list, "drop", "app--0123abcd"], &[]).await;
    assert_eq!(output.status.code(), Some(0), "{}", err(&output));
    assert_eq!(node.drops()[0].key, "app--0123abcd");
    let frames_before = node.frames();

    let output = drop_cli(home.path(), &["-r", &list, "drop", "no-such-thing"], &[]).await;
    assert_eq!(output.status.code(), Some(1));
    let message = err(&output);
    assert!(message.contains("existing checkout path"), "{message}");
    assert!(message.contains("copy key"), "{message}");
    assert_eq!(node.drops().len(), 1, "nothing was sent for it");
    assert_eq!(node.frames(), frames_before, "no gossip question either");
}

#[tokio::test]
async fn drop_on_a_busy_node_exits_non_zero_and_wait_reaches_the_node() {
    let home = tempfile::tempdir().unwrap();
    let busy = Node::start(Behavior::Answer(DropOutcome::Busy, 0)).await;
    let free = Node::start(Behavior::Answer(DropOutcome::NotFound, 0)).await;
    let list = remotes(&[&busy, &free]);

    let output = drop_cli(home.path(), &["-r", &list, "drop", "app--0123abcd"], &[]).await;
    assert_eq!(output.status.code(), Some(1), "{}", err(&output));
    assert!(
        out(&output).contains(&format!("{}: busy", busy.addr)),
        "{}",
        out(&output)
    );
    assert_eq!(busy.drops()[0].wait_secs, 0);

    let output = drop_cli(
        home.path(),
        &["-r", &list, "drop", "app--0123abcd", "--wait", "5"],
        &[],
    )
    .await;
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(busy.drops()[1].wait_secs, 5);
}

#[tokio::test]
async fn drop_reports_an_old_gateway_and_still_serves_the_others() {
    let home = tempfile::tempdir().unwrap();
    let old = Node::start(Behavior::Silent).await;
    let current = Node::start(Behavior::Answer(DropOutcome::Removed, 7)).await;
    let started = std::time::Instant::now();
    let output = drop_cli(
        home.path(),
        &["-r", &remotes(&[&old, &current]), "drop", "app--0123abcd"],
        &[],
    )
    .await;
    assert!(started.elapsed() < Duration::from_secs(40));
    assert_eq!(output.status.code(), Some(0), "{}", err(&output));
    let text = out(&output);
    assert!(
        text.contains(&format!("{}: does not support drop", old.addr)),
        "{text}"
    );
    assert!(
        text.contains(&format!("{}: removed", current.addr)),
        "{text}"
    );
}

#[tokio::test]
async fn drop_of_a_pinned_checkout_still_reaches_every_node() {
    let ws = prod_code_testkit::Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname=\"pinned\"\nversion=\"0.1.0\"\nedition=\"2024\"\n",
        ),
        ("src/lib.rs", "pub fn pinned() {}\n"),
    ]);
    let pinned = Node::start(Behavior::Answer(DropOutcome::Removed, 1)).await;
    let other = Node::start(Behavior::Answer(DropOutcome::Removed, 2)).await;
    let third = Node::start(Behavior::Answer(DropOutcome::NotFound, 0)).await;
    // A fourth node is known only through the gossip of the pinned one.
    let fourth = Node::start(Behavior::Answer(DropOutcome::Removed, 4)).await;
    pinned.knows(&[&fourth]);
    let output = drop_cli(
        &ws.root(),
        &["--pin-node", &pinned.addr.to_string(), "drop"],
        &[("PROD_CODE_REMOTE", remotes(&[&other, &third]))],
    )
    .await;
    assert_eq!(output.status.code(), Some(0), "{}", err(&output));
    let key = prod_code_mcp::sync::workspace_identity(&ws.root()).name;
    assert!(fourth.frames().is_empty(), "unregistered peer contacted");
    for node in [&pinned, &other, &third] {
        assert_eq!(node.drops().len(), 1, "{}", node.addr);
        assert_eq!(node.drops()[0].key, key);
        assert!(node.strangers().is_empty(), "{:?}", node.strangers());
    }
}
