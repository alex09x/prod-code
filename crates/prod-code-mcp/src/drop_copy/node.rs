/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Asking one node to drop a copy, and the report of asking every node.

use std::fmt::Write as _;
use std::net::SocketAddr;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{
    DropOutcome, DropWorkspaceRequest, DropWorkspaceResponse, ProdCodeCodec, WireMessage,
};
use tokio_util::codec::Framed;

use crate::cluster::PROBE_TIMEOUT;

/// How long a node has to answer, on top of the wait asked for.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

/// How many times as long again a node gets that knows the request and has not answered it: it
/// deletes a large copy. A build of 80 GB took more than ten seconds.
const WHILE_DELETING: u32 = 5;

/// What one node answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeDropResult {
    Removed {
        bytes_freed: u64,
    },
    NotFound,
    Busy,
    Refused(String),
    Failed(String),
    /// The node had taken the copy out of use and was not done with its files.
    Deleting,
    /// No decodable answer: a gateway older than the message.
    Unsupported,
    Unreachable(String),
}

/// One node and its answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeDrop {
    pub node: SocketAddr,
    pub result: NodeDropResult,
}

/// The answers of every node to one drop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropReport {
    pub key: String,
    pub nodes: Vec<NodeDrop>,
}

/// Sends the drop of `key` to `node` alone: one connection, no handshake.
pub async fn ask_drop(
    node: SocketAddr,
    key: &str,
    wait_secs: u64,
    reply_timeout: Duration,
) -> NodeDropResult {
    let stream =
        match tokio::time::timeout(PROBE_TIMEOUT, prod_code_protocol::transport::connect(node))
            .await
        {
            Ok(Ok(stream)) => stream,
            Ok(Err(error)) => return NodeDropResult::Unreachable(format!("{error:#}")),
            Err(_) => return NodeDropResult::Unreachable("connect timed out".into()),
        };
    let mut framed = Framed::new(stream, ProdCodeCodec::new());
    let request = WireMessage::DropWorkspaceRequest(DropWorkspaceRequest {
        key: key.to_string(),
        wait_secs,
    });
    if let Err(error) = framed.send(request).await {
        return NodeDropResult::Unreachable(format!("{error:#}"));
    }
    let wait = Duration::from_secs(wait_secs) + reply_timeout;
    let mut answer = tokio::time::timeout(wait, framed.next()).await;
    if answer.is_err() && knows_drops(node).await {
        answer = tokio::time::timeout(WHILE_DELETING * reply_timeout, framed.next()).await;
        if answer.is_err() {
            return NodeDropResult::Deleting;
        }
    }
    match answer {
        Ok(Some(Ok(WireMessage::DropWorkspaceResponse(answer)))) => from_response(answer),
        // A gateway that cannot decode the message closes the connection or answers nothing.
        Ok(Some(Ok(_))) | Ok(Some(Err(_))) | Ok(None) | Err(_) => NodeDropResult::Unsupported,
    }
}

/// Whether `node` answers a drop at all, asked with the name of a copy that nobody has.
async fn knows_drops(node: SocketAddr) -> bool {
    let answer = async {
        let stream = prod_code_protocol::transport::connect(node).await.ok()?;
        let mut framed = Framed::new(stream, ProdCodeCodec::new());
        let nothing = DropWorkspaceRequest {
            key: "no-such-copy--00000000".to_string(),
            wait_secs: 0,
        };
        let request = WireMessage::DropWorkspaceRequest(nothing);
        framed.send(request).await.ok()?;
        framed.next().await?.ok()
    };
    let answer = tokio::time::timeout(2 * PROBE_TIMEOUT, answer).await;
    matches!(answer, Ok(Some(WireMessage::DropWorkspaceResponse(_))))
}

fn from_response(answer: DropWorkspaceResponse) -> NodeDropResult {
    let reason = answer.reason.unwrap_or_default();
    match answer.outcome {
        DropOutcome::Removed => NodeDropResult::Removed {
            bytes_freed: answer.bytes_freed,
        },
        DropOutcome::NotFound => NodeDropResult::NotFound,
        DropOutcome::Busy => NodeDropResult::Busy,
        DropOutcome::Refused => NodeDropResult::Refused(reason),
        DropOutcome::Failed => NodeDropResult::Failed(reason),
    }
}

/// Sends the drop to every node at once; a slow or silent node does not hold up the others.
pub async fn drop_everywhere(
    nodes: &[SocketAddr],
    key: &str,
    wait_secs: u64,
    reply_timeout: Duration,
) -> DropReport {
    let answers = futures_util::future::join_all(
        nodes
            .iter()
            .map(|node| ask_drop(*node, key, wait_secs, reply_timeout)),
    )
    .await;
    DropReport {
        key: key.to_string(),
        nodes: nodes
            .iter()
            .zip(answers)
            .map(|(node, result)| NodeDrop {
                node: *node,
                result,
            })
            .collect(),
    }
}

impl DropReport {
    /// One line per node, then a summary line when nothing was removed anywhere.
    pub fn render(&self) -> String {
        let mut text = String::new();
        for entry in &self.nodes {
            let _ = writeln!(text, "{}: {}", entry.node, entry.result.describe());
        }
        if self.nodes.is_empty() {
            let _ = writeln!(
                text,
                "no node is configured; set PROD_CODE_REMOTE or pass --remote"
            );
        } else if self
            .nodes
            .iter()
            .all(|entry| entry.result == NodeDropResult::NotFound)
        {
            let _ = writeln!(
                text,
                "no node holds a copy named {}: nothing to remove",
                self.key
            );
        }
        text
    }

    /// Whether the command failed: a node was busy or could not remove the copy, or no node
    /// could be reached. No copy anywhere is not a failure.
    pub fn failed(&self) -> bool {
        let unreachable = |entry: &NodeDrop| matches!(entry.result, NodeDropResult::Unreachable(_));
        self.nodes.is_empty()
            || self.nodes.iter().all(unreachable)
            || self.nodes.iter().any(|entry| {
                matches!(
                    entry.result,
                    NodeDropResult::Busy | NodeDropResult::Refused(_) | NodeDropResult::Failed(_)
                )
            })
    }
}

impl NodeDropResult {
    fn describe(&self) -> String {
        match self {
            Self::Removed { bytes_freed } => {
                format!("removed, apparent size {}", human_bytes(*bytes_freed))
            }
            Self::NotFound => "no such copy".into(),
            Self::Busy => "busy: a session or a running command uses the copy; nothing was \
                           removed (retry, or pass --wait SECS to wait for it)"
                .into(),
            Self::Refused(reason) => format!("refused: {reason}"),
            Self::Failed(reason) => format!("failed: {reason}"),
            Self::Deleting => "still deleting the copy: a large one takes longer, and the node \
                               finishes it by itself"
                .into(),
            Self::Unsupported => "does not support drop (update the gateway)".into(),
            Self::Unreachable(error) => format!("unreachable: {error}"),
        }
    }
}

fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
