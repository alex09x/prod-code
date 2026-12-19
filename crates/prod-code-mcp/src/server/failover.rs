/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::net::SocketAddr;
use std::path::Path;

#[cfg(test)]
#[path = "failover_tests.rs"]
mod tests;

/// Whether an error is an initial transport connection failure that can be safely retried.
///
/// A command (`code_exec`) is never replayed once it may have started: if the gateway received
/// it and the connection dropped, running it again on another node can repeat its side effects
/// (a database migration, an external API call). A gateway that could not even be reached ran
/// nothing, so that command moves to another node like any other call (#2110). Any error where
/// the command result is unknown is non-retryable.
pub fn is_retryable_connection_error(tool_name: &str, e: &anyhow::Error) -> bool {
    // A plaintext refusal is final for every tool: the call is never re-routed to another node.
    if is_local_tls_config_error(e) || super::failover_pin::is_plaintext_refusal(e) {
        return false;
    }
    if tool_name == "code_exec" {
        return super::failover_pin::is_unstarted_connection_error(e);
    }
    let msg = format!("{e:#}").to_lowercase();
    if msg.contains("result is unknown")
        || msg.contains("during exec")
        || msg.contains("command's result is unknown")
        || is_busy_analyzer_timeout(&msg)
    {
        return false;
    }
    msg.contains("failed to connect to remote gateway")
        || msg.contains("connection refused")
        || msg.contains("no route to host")
        || msg.contains("network is unreachable")
        || msg.contains("timed out")
        || msg.contains("timeout")
        || msg.contains("broken pipe")
        || msg.contains("connection reset")
        || msg.contains("connection closed")
        || msg.contains("closed the connection")
        || msg.contains("transport closed")
        || msg.contains("server closed connection")
        || msg.contains("capacity: this node has no memory")
        || msg.contains("gateway refused the session: capacity")
        || msg.contains("this node has no memory for a new")
        || msg.contains("refused for capacity")
        || msg.contains("capacity admission")
        || msg.contains("no space left on device")
        || msg.contains("short of disk")
        || msg.contains("pre-flight workspace sync failed")
        || msg.contains("sync probe response")
}

/// Whether `e` is the local configuration error of a non-loopback gateway without mutual TLS
/// (or an SSH loopback tunnel). The wrapped "failed to connect" text does not make it a
/// connection failure: moving the call elsewhere cannot fix a missing local setting, so the
/// error is returned as it is.
pub(crate) fn is_local_tls_config_error(e: &anyhow::Error) -> bool {
    let marker = prod_code_protocol::transport::client::LOCAL_TLS_CONFIG_MESSAGE.to_lowercase();
    format!("{e:#}").to_lowercase().contains(&marker)
}

/// Whether the lowercased `msg` is a node that answered and was slow: an analyzer request that
/// outlived its wait, or a call that queued behind another one in this client (#1814). Such a
/// node is alive and busy; another node would start the same work from cold, and moving the
/// workspace there would outlast the call that asked.
fn is_busy_analyzer_timeout(msg: &str) -> bool {
    (msg.contains("timeout waiting for ") && !msg.contains("sync probe"))
        || msg.contains("(including sync and engine load)")
}

/// Choose a compatible live worker from the configured addresses.
pub async fn rediscover_node(old: SocketAddr, workspace_root: &Path) -> Option<SocketAddr> {
    // A pinned workspace searches only the addresses its pin allows (#1793).
    let policy = crate::cluster::node_policy();
    if policy.is_pinned() {
        return super::failover_pin::rediscover_pinned(
            old,
            workspace_root,
            &policy,
            crate::cluster::node_status,
        )
        .await;
    }
    rediscover_node_with(
        old,
        workspace_root,
        crate::cluster::known_cluster_nodes(),
        crate::cluster::node_status,
    )
    .await
}

/// Query only known endpoints, excluding the failed worker.
pub(crate) async fn rediscover_node_with<S, SF>(
    old: SocketAddr,
    workspace_root: &Path,
    known: Option<Vec<SocketAddr>>,

    node_status: S,
) -> Option<SocketAddr>
where
    S: Fn(SocketAddr) -> SF,
    SF: std::future::Future<Output = anyhow::Result<prod_code_protocol::StatusResponse>>,
{
    let mut seeds = vec![old];
    if let Some(known) = known {
        for n in known {
            if !seeds.contains(&n) {
                seeds.push(n);
            }
        }
    }

    // Detect required engine and OS for this workspace.
    let (subproject, detected_engine) = crate::sync::engine_project(workspace_root, workspace_root);
    let macos_cgo = match detected_engine {
        Some("go") => {
            let target_dir = subproject
                .as_ref()
                .map(|sub| workspace_root.join(sub))
                .unwrap_or_else(|| workspace_root.to_path_buf());
            crate::sync::macos_only_cgo(&target_dir)
        }
        _ => None,
    };
    let needs_macos = detected_engine == Some("swift") || macos_cgo.is_some();

    #[cfg(unix)]
    match crate::cluster::coordinator::choose(
        &seeds[1..],
        &crate::sync::workspace_identity(workspace_root).name,
        detected_engine,
        needs_macos.then_some("macos"),
        None,
    )
    .await
    {
        Ok(Some(node)) => return Some(node),
        Err(_) => return None,
        Ok(None) => {}
    }

    let mut candidates = Vec::new();
    for seed in seeds {
        if seed == old {
            continue;
        }
        if let Ok(st) = node_status(seed).await {
            if needs_macos && !crate::cluster::runs_os(&st, "macos") {
                continue;
            }
            if let Some(engine) = detected_engine {
                if !crate::cluster::supports_engine(&st, engine) {
                    continue;
                }
            }
            candidates.push((seed, st.congestion_score()));
        }
    }
    crate::cluster::choose_best_node(&candidates)
}
