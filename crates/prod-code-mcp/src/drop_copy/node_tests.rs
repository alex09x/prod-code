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
use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{
    ClusterResponse, DropOutcome, DropWorkspaceRequest, DropWorkspaceResponse, PeerInfo,
    ProdCodeCodec, StatusResponse, WireMessage,
};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio_util::codec::Framed;

/// What a fake gateway does with a drop request.
#[derive(Clone)]
pub(super) enum Behavior {
    Answer(DropWorkspaceResponse),
    /// It has [`LARGE`] alone and deletes it for so long.
    Deletes(Duration),
    /// An old gateway: it reads the frame and never answers.
    Silent,
}

const LARGE: &str = "app--0123abcd";

pub(super) struct Fake {
    pub addr: SocketAddr,
    /// The name of every frame received.
    pub seen: Arc<Mutex<Vec<String>>>,
    pub requests: Arc<Mutex<Vec<DropWorkspaceRequest>>>,
    /// The other nodes this one names when asked for the cluster.
    pub peers: Arc<Mutex<Vec<SocketAddr>>>,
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

impl Fake {
    pub fn frames_other_than_drop_and_gossip(&self) -> Vec<String> {
        let seen = self.seen.lock().unwrap();
        seen.iter()
            .filter(|name| !matches!(name.as_str(), "DropWorkspaceRequest" | "ClusterRequest"))
            .cloned()
            .collect()
    }
}

pub(super) async fn fake_gateway(behavior: Behavior) -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let peers = Arc::new(Mutex::new(Vec::new()));
    let (task_seen, task_requests) = (Arc::clone(&seen), Arc::clone(&requests));
    let task_peers = Arc::clone(&peers);
    tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                return;
            };
            let (behavior, seen, requests, peers) = (
                behavior.clone(),
                Arc::clone(&task_seen),
                Arc::clone(&task_requests),
                Arc::clone(&task_peers),
            );
            tokio::spawn(async move {
                let mut framed = Framed::new(socket, ProdCodeCodec::new());
                while let Some(Ok(message)) = framed.next().await {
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
                    let is_large = request.key == LARGE;
                    requests.lock().unwrap().push(request);
                    match &behavior {
                        Behavior::Deletes(time) => {
                            if is_large {
                                tokio::time::sleep(*time).await;
                            }
                            let answer = DropWorkspaceResponse {
                                outcome: match is_large {
                                    true => DropOutcome::Removed,
                                    false => DropOutcome::NotFound,
                                },
                                bytes_freed: 7,
                                reason: None,
                            };
                            let _ = framed
                                .send(WireMessage::DropWorkspaceResponse(answer))
                                .await;
                        }
                        Behavior::Answer(answer) => {
                            let _ = framed
                                .send(WireMessage::DropWorkspaceResponse(answer.clone()))
                                .await;
                        }
                        Behavior::Silent => {
                            tokio::time::sleep(Duration::from_secs(120)).await;
                        }
                    }
                }
            });
        }
    });
    Fake {
        addr,
        seen,
        requests,
        peers,
    }
}

pub(super) fn answer(outcome: DropOutcome, bytes_freed: u64) -> Behavior {
    Behavior::Answer(DropWorkspaceResponse {
        outcome,
        bytes_freed,
        reason: None,
    })
}

#[tokio::test]
async fn every_node_gets_the_request_and_each_answer_has_its_line() {
    let removed = fake_gateway(answer(DropOutcome::Removed, 3 * 1024 * 1024)).await;
    let absent = fake_gateway(answer(DropOutcome::NotFound, 0)).await;
    let report = drop_everywhere(
        &[removed.addr, absent.addr],
        "app--0123abcd",
        0,
        Duration::from_secs(5),
    )
    .await;
    let text = report.render();
    assert!(
        text.contains(&format!("{}: removed, apparent size 3.0 MB", removed.addr)),
        "{text}"
    );
    assert!(
        text.contains(&format!("{}: no such copy", absent.addr)),
        "{text}"
    );
    assert!(!report.failed(), "{text}");
    for node in [&removed, &absent] {
        let requests = node.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].key, "app--0123abcd");
    }
}

#[tokio::test]
async fn busy_fails_the_command_and_the_wait_reaches_the_node() {
    let busy = fake_gateway(answer(DropOutcome::Busy, 0)).await;
    let report = drop_everywhere(&[busy.addr], "app--0123abcd", 0, Duration::from_secs(5)).await;
    assert!(report.render().contains("busy"), "{}", report.render());
    assert!(report.failed());
    assert_eq!(busy.requests.lock().unwrap()[0].wait_secs, 0);

    let waited = fake_gateway(answer(DropOutcome::Busy, 0)).await;
    drop_everywhere(&[waited.addr], "app--0123abcd", 5, Duration::from_secs(5)).await;
    assert_eq!(waited.requests.lock().unwrap()[0].wait_secs, 5);
}

/// Deleting a build of 80 GB took longer than a node has to answer, and a gateway of the newest
/// version was said not to support the request.
#[tokio::test]
async fn a_node_that_deletes_a_large_copy_gets_the_time_for_it() {
    let limit = Duration::from_millis(400);
    let done = fake_gateway(Behavior::Deletes(2 * limit)).await;
    let not_yet = fake_gateway(Behavior::Deletes(100 * limit)).await;
    let report = drop_everywhere(&[done.addr, not_yet.addr], LARGE, 0, limit).await;
    let text = report.render();
    assert_eq!(
        report.nodes[0].result,
        NodeDropResult::Removed { bytes_freed: 7 }
    );
    assert_eq!(report.nodes[1].result, NodeDropResult::Deleting);
    assert!(
        text.contains(&format!("{}: still deleting the copy", not_yet.addr)),
        "{text}"
    );
    assert!(!report.failed(), "{text}");
    for node in [&done, &not_yet] {
        let requests = node.requests.lock().unwrap();
        let large = requests.iter().filter(|request| request.key == LARGE);
        assert_eq!(large.count(), 1, "{requests:?}");
    }
}

#[tokio::test]
async fn a_node_that_never_answers_does_not_support_drop_and_does_not_hold_up_the_rest() {
    let old = fake_gateway(Behavior::Silent).await;
    let current = fake_gateway(answer(DropOutcome::Removed, 10)).await;
    let started = Instant::now();
    let report = drop_everywhere(
        &[old.addr, current.addr],
        "app--0123abcd",
        0,
        Duration::from_millis(400),
    )
    .await;
    assert!(started.elapsed() < Duration::from_secs(20));
    assert_eq!(report.nodes[0].result, NodeDropResult::Unsupported);
    assert!(matches!(
        report.nodes[1].result,
        NodeDropResult::Removed { bytes_freed: 10 }
    ));
    let text = report.render();
    assert!(text.contains("does not support drop"), "{text}");
    assert!(
        !report.failed(),
        "an old gateway alone is not a failure: {text}"
    );
}

#[tokio::test]
async fn no_node_reachable_fails_and_no_copy_anywhere_does_not() {
    // Port 0 can never be listened on, so a connect to it always fails. A port taken from a
    // dropped listener could be bound again by a test running in parallel and answer.
    let dead = SocketAddr::from(([127, 0, 0, 1], 0));
    let report = drop_everywhere(&[dead], "app--0123abcd", 0, Duration::from_secs(1)).await;
    assert!(matches!(
        report.nodes[0].result,
        NodeDropResult::Unreachable(_)
    ));
    assert!(report.failed());

    let a = fake_gateway(answer(DropOutcome::NotFound, 0)).await;
    let b = fake_gateway(answer(DropOutcome::NotFound, 0)).await;
    let report = drop_everywhere(
        &[a.addr, b.addr],
        "app--0123abcd",
        0,
        Duration::from_secs(5),
    )
    .await;
    assert!(!report.failed());
    assert!(
        report.render().contains("nothing to remove"),
        "{}",
        report.render()
    );
}
