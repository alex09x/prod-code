/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The other nodes that a checkout's work may go to when its own node lacks something, such as a
//! test runner.

use super::discover::node_status;
use super::pin::{NodePolicy, PinMode};
use super::routing::{ROUTING, placement_workspace};
use super::selection::{rendezvous_order, runs_os, status_fits};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

/// Where work on one checkout may run besides its own node.
#[derive(Debug, Clone, Default)]
pub(crate) struct Reach {
    nodes: Vec<SocketAddr>,
    workspace: String,
    pub policy: NodePolicy,
    /// What holds the checkout to one node, as a message says it.
    pub pin: Option<String>,
    /// An empty directory to ask the other nodes from. A question from the checkout would put a
    /// copy of it on each of them.
    pub from: Option<PathBuf>,
}

impl Reach {
    /// Of the checkout at `root`, under the policy that governs it now. Without a cluster, as in
    /// a program that was given one node, there is no other. `state` is where the client keeps
    /// its own files.
    pub fn of(root: &Path, state: Option<&Path>) -> Self {
        let Some(routing) = ROUTING.get() else {
            return Self::default();
        };
        let workspace = placement_workspace(root);
        let from = state.map(|state| state.join("ask-for-tools"));
        let from = from.filter(|from| std::fs::create_dir_all(from).is_ok());
        match super::pin_scope::effective_policy(root, &routing.policy) {
            Ok(policy) => Self::under(policy, &routing.nodes, workspace, from),
            // A pin that cannot be read may be any.
            Err(error) => Self {
                pin: Some(format!("{error:#}")),
                ..Self::default()
            },
        }
    }

    pub fn under(
        policy: NodePolicy,
        nodes: &[SocketAddr],
        workspace: String,
        from: Option<PathBuf>,
    ) -> Self {
        let pin = (policy.mode == PinMode::Strict).then(|| policy.describe());
        let allowed = |node: &SocketAddr| pin.is_none() && policy.allows(*node);
        Self {
            nodes: nodes.iter().copied().filter(allowed).collect(),
            workspace,
            policy,
            pin,
            from,
        }
    }

    /// The nodes besides `node` that serve `engine` and run `os` when it is needed. First come
    /// those with room and little load, Macs after them. The order is the same every time as long
    /// as that holds, so that a checkout does not get a copy on one node after another.
    pub async fn others(
        &self,
        node: SocketAddr,
        engine: &str,
        os: Option<&str>,
    ) -> Vec<SocketAddr> {
        let order = rendezvous_order(&self.nodes, &self.workspace);
        let asked = order.into_iter().filter(|other| *other != node);
        let asked = asked.map(|other| async move { (other, node_status(other).await) });
        let mut fit: Vec<_> = futures_util::future::join_all(asked)
            .await
            .into_iter()
            .filter_map(|(other, status)| {
                let status = status.ok()?;
                let last = (
                    status.host.pressure().is_some(),
                    os.is_none() && runs_os(&status, "macos"),
                    status.congestion_score() >= 0.80,
                );
                status_fits(&status, Some(engine), os).then_some((last, other))
            })
            .collect();
        fit.sort_by_key(|(last, _)| *last);
        fit.into_iter().map(|(_, other)| other).collect()
    }
}
