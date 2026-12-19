/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Only the gateway's explicit disk admission failure proves a command never started.
//! A broken connection, timeout or output frame ends the opportunity to move it.

use super::progress::{ExecMonitor, Prepared, prepare_rooted};
use crate::cluster::{self, PinMode, selection::status_fits};
use crate::sync::{WorkspaceIdentity, confirm_node_mirror};
use anyhow::Result;
use prod_code_protocol::WireMessage;
use std::net::SocketAddr;
use std::path::Path;

type Frame = Option<std::io::Result<WireMessage>>;

pub(super) struct Started {
    pub remote: SocketAddr,
    pub prepared: Prepared,
    pub monitor: ExecMonitor,
    pub first: Frame,
}

fn refused(message: &WireMessage) -> bool {
    let error = match message {
        WireMessage::ExecExit(e)
            if e.exit_code.is_none() && !e.timed_out && e.usage.is_none() && e.duration_ms == 0 =>
        {
            e.error.as_deref()
        }
        WireMessage::RemoteExecResult(e)
            if e.exit_code.is_none() && !e.timed_out && e.usage.is_none() && e.duration_ms == 0 =>
        {
            e.error.as_deref()
        }
        _ => None,
    };
    error.is_some_and(is_disk_refusal)
}

/// A gateway's disk refusal: `refused: node H has only 4% free on P`, or the older
/// `refused: node H has only 42.2 GB free on P (95% full)` from gateways before #2290.
pub(super) fn is_disk_refusal(s: &str) -> bool {
    s.starts_with("refused: node ")
        && s.contains(" has only ")
        && (s.contains("% free on ")
            || ((s.contains(" GB free on ") || s.contains(" GB free (")) && s.ends_with("% full)")))
}

/// What is added to a refusal when no other node takes the run. A strict pin forbids moving, and
/// the message says so, naming the pinned node (#2290).
pub(super) fn no_alternative_note(remote: SocketAddr, strict: bool) -> String {
    if strict {
        format!(
            ". The command did not start: the pin to {remote} forbids moving to another node. \
             Free space on {remote} or unpin the workspace."
        )
    } else {
        ". The command did not start. No other eligible node was available. \
         Check `prod-code cluster`, free space or select a compatible node with --remote."
            .to_string()
    }
}

async fn alternative(
    root: &Path,
    subdir: Option<&str>,
    tried: &[SocketAddr],
) -> Option<SocketAddr> {
    let policy = cluster::policy_for_root(root).ok()?;
    let nodes = match policy.mode {
        PinMode::Strict => return None,
        PinMode::Listed => policy.allowed(),
        PinMode::Auto => cluster::known_cluster_nodes()?,
    };
    let engine = cluster::engine_for_path(root, subdir.unwrap_or("."));
    let project = root.join(subdir.unwrap_or("."));
    let os = match engine {
        Some("swift") => Some("macos"),
        Some("go") => crate::sync::macos_only_cgo(&project).map(|_| "macos"),
        _ => None,
    };
    let mut candidates = Vec::new();
    for addr in nodes {
        if !tried.contains(&addr)
            && policy.allows(addr)
            && let Ok(status) = cluster::node_status(addr).await
            && status.host.pressure().is_none()
            && status_fits(&status, engine, os)
        {
            candidates.push((addr, status.congestion_score()));
        }
    }
    cluster::choose_best_node(&candidates)
}

pub(super) async fn start(
    mut remote: SocketAddr,
    root: &Path,
    identity: &WorkspaceIdentity,
    request: WireMessage,
    output: &mut impl FnMut(bool, &[u8]),
) -> Result<Started> {
    let (timeout, subdir) = match &request {
        WireMessage::ExecRequest(r) => (r.timeout_secs, r.subdir.as_deref()),
        WireMessage::RemoteExecRequest(r) => (r.timeout_secs, r.subdir.as_deref()),
        _ => anyhow::bail!("expected an execution request"),
    };
    let mut tried = Vec::new();
    loop {
        let mut prepared = prepare_rooted(remote, root, identity, output).await?;
        // The node the connection reached, which a pin may have moved off `remote` (#2266).
        let connected = prepared.remote;
        // A run moved off a node that refused it starts only once the node it moved to holds the
        // checkout's state: its own copy may be older than the watermark says.
        if !tried.is_empty() {
            confirm_node_mirror(&mut prepared.framed, root, identity).await?;
        }
        let mut monitor = ExecMonitor::new(timeout);
        monitor.send(&mut prepared.framed, request.clone()).await?;
        let mut first = loop {
            match monitor.next(&mut prepared.framed, output).await? {
                Some(Ok(WireMessage::Pong | WireMessage::LspPayload(_))) => continue,
                other => break other,
            }
        };
        if let Some(Ok(message)) = &mut first
            && refused(message)
        {
            tried.push(connected);
            if let Some(peer) = alternative(root, subdir, &tried).await {
                output(
                    true,
                    format!(
                        "[prod-code] {connected} refused before start (disk space), moving to {peer}\n"
                    )
                    .as_bytes(),
                );
                remote = peer;
                continue;
            }
            let error = match message {
                WireMessage::ExecExit(exit) => exit.error.as_mut(),
                WireMessage::RemoteExecResult(result) => result.error.as_mut(),
                _ => None,
            };
            let strict = cluster::policy_for_root(root).is_ok_and(|p| p.mode == PinMode::Strict);
            if let Some(error) = error {
                error.push_str(&no_alternative_note(remote, strict));
            }
        }
        return Ok(Started {
            remote: connected,
            prepared,
            monitor,
            first,
        });
    }
}
