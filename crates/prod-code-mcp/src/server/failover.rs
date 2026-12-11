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
    super::failover_pin::is_disk_refusal(e)
        || msg.contains("failed to connect to remote gateway")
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

/// Whether the lowercased `msg` is a node that answered and was slow: an analyzer request that
/// outlived its wait, or a call that queued behind another one in this client (#1814). Such a
/// node is alive and busy; another node would start the same work from cold, and moving the
/// workspace there would outlast the call that asked.
fn is_busy_analyzer_timeout(msg: &str) -> bool {
    (msg.contains("timeout waiting for ") && !msg.contains("sync probe"))
        || msg.contains("(including sync and engine load)")
}

/// Run a 250ms UDP discovery probe (multicast + unicast to the old address) and return
/// the best live node that can serve this workspace's engine and OS requirements.
///
/// Routing priority:
/// 1. Only consider nodes that support the required engine and OS (e.g., Swift requires macOS)
/// 2. Nodes that already have the current workspace loaded (warm engine, no cold start)
/// 3. Among those (or all candidates if none has it), pick the one with the most available memory
///    and the lowest load.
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
        |seeds| async move {
            tokio::task::spawn_blocking(move || prod_code_protocol::discovery::discover(&seeds))
                .await
                .ok()
                .unwrap_or_default()
        },
        crate::cluster::node_status,
    )
    .await
}

/// [`rediscover_node`] with the known nodes, the UDP discovery and the TCP status query given.
pub(crate) async fn rediscover_node_with<D, DF, S, SF>(
    old: SocketAddr,
    workspace_root: &Path,
    known: Option<Vec<SocketAddr>>,
    discover: D,
    node_status: S,
) -> Option<SocketAddr>
where
    D: FnOnce(Vec<SocketAddr>) -> DF,
    DF: std::future::Future<Output = Vec<prod_code_protocol::discovery::DiscoveredNode>>,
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
    let nodes = discover(seeds.clone()).await;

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

    if nodes.is_empty() {
        // Fallback: query known cluster nodes over TCP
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
        return crate::cluster::choose_best_node(&candidates);
    }

    // Log what we found.
    for n in &nodes {
        tracing::debug!(
            addr = %n.addr,
            engines = ?n.engines,
            cpus = n.cpus,
            mem_avail_mb = n.mem_avail_mb,
            mem_total_mb = n.mem_total_mb,
            rss_mb = n.rss_mb,
            load = n.load_per_cpu,
            sessions = n.sessions,
            workspaces = n.workspaces.len(),
            "discovered node"
        );
    }

    // Exclude the dead node (unless it's the only one that answered).
    let viable: Vec<_> = nodes.iter().filter(|n| n.addr != old).collect();
    let viable = if viable.is_empty() {
        nodes.iter().collect()
    } else {
        viable
    };

    // Filter by required engine and OS!
    let candidates: Vec<_> = viable
        .into_iter()
        .filter(|n| {
            if let Some(engine) = detected_engine {
                let has_engine = n.engines.iter().any(|e| {
                    e.as_str() == engine
                        || e.strip_prefix(engine)
                            .is_some_and(|rest| rest.starts_with(' '))
                });
                if !has_engine {
                    return false;
                }
            }
            if needs_macos {
                let has_macos = n
                    .engines
                    .iter()
                    .any(|e| e == "swift" || e.starts_with("swift "));
                if !has_macos {
                    return false;
                }
            }
            true
        })
        .collect();

    if candidates.is_empty() {
        tracing::warn!(
            engine = ?detected_engine,
            needs_macos,
            "no discovered nodes support the required engine/OS for this workspace"
        );
        return None;
    }

    // The workspace identity (directory basename) — matches what the gateway uses.
    let ws_name = workspace_root
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");

    // Prefer a node that already has this workspace loaded (warm engine),
    // provided it has sufficient memory (at least 512 MB available).
    let warm: Vec<_> = candidates
        .iter()
        .filter(|n| n.workspaces.iter().any(|w| w.name == ws_name) && n.mem_avail_mb >= 512)
        .copied()
        .collect();

    // Prefer nodes with at least 512 MB available memory if any exist.
    let roomy: Vec<_> = candidates
        .iter()
        .filter(|n| n.mem_avail_mb >= 512)
        .copied()
        .collect();

    let pool = if !warm.is_empty() {
        &warm
    } else if !roomy.is_empty() {
        &roomy
    } else {
        &candidates
    };

    // Score: more available memory is better, lower load is better.
    let score = |n: &&&prod_code_protocol::discovery::DiscoveredNode| {
        n.mem_avail_mb as f64 - n.load_per_cpu * 10000.0
    };
    let mut ranked: Vec<_> = pool.iter().collect();
    ranked.sort_by(|a, b| {
        score(b)
            .partial_cmp(&score(a))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    // A node short of disk space is passed over for the next best one while any other remains
    // (a node whose status cannot be read is not held against it).
    for n in &ranked {
        let short_of_disk = node_status(n.addr)
            .await
            .is_ok_and(|status| status.host.pressure().is_some());
        if !short_of_disk {
            return Some(n.addr);
        }
    }
    ranked.first().map(|n| n.addr)
}
