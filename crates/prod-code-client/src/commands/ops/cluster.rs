/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

mod rebalance;

use crate::commands::output_line;
use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{ProdCodeCodec, WireMessage};
use std::net::SocketAddr;
use tokio_util::codec::Framed;

/// What `cluster` says after a node's host figures: short and taking no new workspace below 5%
/// free (or memory past its limit), a soft disk warning from 5% up to 10% free, or nothing (#2290).
fn host_note(host: &prod_code_protocol::HostResources) -> &'static str {
    if host.takes_no_workspaces() {
        " — short, takes no new workspaces"
    } else if host.soft_disk_warning().is_some() {
        " — soft disk warning, under 10% free"
    } else {
        ""
    }
}

/// A gateway's status as one JSON object for scripts (#398): the fields as the gateway sent
/// them, plus the address asked, the round trip, and whether the node is healthy and if not why.
pub fn status_snapshot(
    remote: SocketAddr,
    rtt: std::time::Duration,
    status: &prod_code_protocol::StatusResponse,
) -> serde_json::Value {
    let mut snapshot = serde_json::to_value(status).unwrap_or_default();
    if let Some(object) = snapshot.as_object_mut() {
        let pressure = status.host.pressure();
        object.insert("remote".into(), serde_json::json!(remote.to_string()));
        object.insert(
            "rtt_ms".into(),
            serde_json::json!(rtt.as_secs_f64() * 1000.0),
        );
        object.insert("healthy".into(), serde_json::json!(pressure.is_none()));
        object.insert("pressure".into(), serde_json::json!(pressure));
        object.insert(
            "congestion_score".into(),
            serde_json::json!(status.congestion_score()),
        );
    }
    snapshot
}

/// Query remote gateway for health and status snapshot.
pub async fn run_status_probe(
    remote: SocketAddr,
    json: bool,
    fallback_note: Option<String>,
) -> Result<()> {
    let start = std::time::Instant::now();
    let stream = prod_code_protocol::transport::connect(remote)
        .await
        .with_context(|| format!("Failed to connect to prod-code gateway at {remote}"))?;
    let rtt = start.elapsed();

    let mut framed = Framed::new(stream, ProdCodeCodec::new());
    framed.send(WireMessage::StatusRequest).await?;

    if let Some(msg) = framed.next().await {
        match msg? {
            WireMessage::StatusResponse(resp) if json => {
                let mut snapshot = status_snapshot(remote, rtt, &resp);
                if let Some(note) = &fallback_note
                    && let Some(obj) = snapshot.as_object_mut()
                {
                    obj.insert("fallback_transport".to_string(), serde_json::json!(note));
                }
                println!("{}", serde_json::to_string_pretty(&snapshot)?);
            }
            WireMessage::StatusResponse(resp) => {
                let hours = resp.uptime_seconds / 3600;
                let minutes = (resp.uptime_seconds % 3600) / 60;
                let seconds = resp.uptime_seconds % 60;

                println!("⚡ prod-code Remote Code Intelligence Gateway");
                println!("────────────────────────────────────────────────────");
                let note_suffix = fallback_note
                    .as_deref()
                    .map(|n| format!(" [{n}]"))
                    .unwrap_or_default();
                println!("Remote Address:    {remote} ({:.2?} RTT){note_suffix}", rtt);
                if let Some(v) = &resp.version {
                    let commit_suffix = resp
                        .git_commit
                        .as_deref()
                        .map(|c| format!(" (commit {c})"))
                        .unwrap_or_default();
                    println!("Gateway Version:   {}{}", v, commit_suffix);
                } else if let Some(c) = &resp.git_commit {
                    println!("Gateway Commit:    {}", c);
                }
                println!("Server PID:        {}", resp.server_pid);
                println!("Uptime:            {}h {}m {}s", hours, minutes, seconds);
                if let Some(mb) = resp.memory_rss_mb() {
                    println!("Memory RSS:        {:.2} MB", mb);
                }
                println!("Active Sessions:   {}", resp.active_sessions);
                println!("Running Commands:  {}", resp.running_commands.len());
                for line in resp.running_lines() {
                    println!("  • {line}");
                }
                println!("Loaded Workspaces: {}", resp.loaded_workspaces);
                for line in resp.index_lines() {
                    println!("  • {line}");
                }
                println!(
                    "Queries Handled:   {} (in-flight: {})",
                    resp.total_queries, resp.active_queries
                );
                println!("Engines Available: {}", resp.detected_engines.join(", "));
                let host = resp.host.describe();
                if !host.is_empty() {
                    println!("Host Resources:    {host}");
                }
                if resp.host.takes_no_workspaces() {
                    let why = resp.host.pressure().unwrap_or_default();
                    println!("Status:            SHORT ({why}): new workspaces go to other nodes");
                } else if let Some(warning) = resp.host.soft_disk_warning() {
                    println!(
                        "Status:            WARNING ({warning}): new workspaces prefer other nodes"
                    );
                } else {
                    println!("Status:            HEALTHY");
                }
            }
            WireMessage::Disconnect { reason } => {
                anyhow::bail!("the gateway at {remote} closed the connection: {reason}")
            }
            other => anyhow::bail!("Unexpected response from gateway: {:?}", other),
        }
    } else {
        anyhow::bail!("Gateway closed connection without responding");
    }

    Ok(())
}

/// answers, each configured node's status snapshot or the error it gave, and where the checkout
/// is placed.
pub async fn cluster_snapshot(
    nodes: &[SocketAddr],
    workspace_name: &str,
    engine: Option<&str>,
    required_os: Option<&str>,
    rebalance: bool,
) -> serde_json::Value {
    let mut listed = Vec::new();
    for node in nodes {
        let started = std::time::Instant::now();
        listed.push(match prod_code_mcp::cluster::node_status(*node).await {
            Ok(status) => {
                let mut snapshot = status_snapshot(*node, started.elapsed(), &status);
                snapshot["up"] = serde_json::json!(true);
                snapshot
            }
            Err(e) => serde_json::json!({
                "remote": node.to_string(),
                "up": false,
                "error": format!("{e:#}"),
            }),
        });
    }
    let mut rebalance_info = None;
    if rebalance
        && let Some((target, reason, notified_sessions)) =
            rebalance::ask_rebalance_cluster(nodes, workspace_name, engine, required_os).await
    {
        prod_code_mcp::cluster::remember_placement(workspace_name, target);
        rebalance_info = Some(serde_json::json!({
            "target": target.to_string(),
            "reason": reason,
            "notified_sessions": notified_sessions,
            "completion_confirmed": false,
        }));
    }
    let home = prod_code_mcp::cluster::rendezvous_order(nodes, workspace_name)
        .first()
        .map(|n| n.to_string());
    let remembered = prod_code_mcp::cluster::remembered_node(workspace_name);
    let placed_on_is_cached = remembered.is_some_and(|r| !nodes.contains(&r));
    serde_json::json!({

        "nodes": listed,
        "workspace": workspace_name,
        "engine": engine,
        "home": home,
        "placed_on": remembered.map(|n| n.to_string()),
        "placed_on_is_cached": placed_on_is_cached,
        "rebalanced": rebalance_info,
    })
}

/// Show every gateway node and the placement of the current checkout.
pub async fn run_cluster(
    nodes: &[SocketAddr],
    workspace_name: &str,
    engine: Option<&str>,
    workspace_root: Option<&std::path::Path>,
    json: bool,
    rebalance: bool,
) -> Result<()> {
    let required_os = if engine == Some("go") {
        workspace_root
            .and_then(prod_code_mcp::sync::macos_only_cgo)
            .map(|_| "macos")
    } else {
        None
    };
    if json {
        let snapshot =
            cluster_snapshot(nodes, workspace_name, engine, required_os, rebalance).await;
        output_line!("{}", serde_json::to_string_pretty(&snapshot)?);
        return Ok(());
    }
    let rebalanced_target = if rebalance {
        rebalance::ask_rebalance_cluster(nodes, workspace_name, engine, required_os).await
    } else {
        None
    };
    if let Some((target, _, _)) = &rebalanced_target {
        prod_code_mcp::cluster::remember_placement(workspace_name, *target);
    }
    output_line!("⚡ prod-code cluster ({} node(s))", nodes.len());
    output_line!("────────────────────────────────────────────────────");

    let home = prod_code_mcp::cluster::rendezvous_order(nodes, workspace_name)
        .first()
        .copied();
    for node in nodes {
        let started = std::time::Instant::now();
        match prod_code_mcp::cluster::node_status(*node).await {
            Ok(status) => {
                output_line!(
                    "{node:<22} UP    {:>6.2} ms  score {:>5.2}  load {:>5.2}/cpu ({} cpus)  uptime {}h{:02}m  workspaces {}  sessions {}  commands {}  rss {:.0} MB",
                    started.elapsed().as_secs_f64() * 1000.0,
                    status.congestion_score(),
                    status.load_per_cpu().unwrap_or(0.0),
                    status.cpu_count.unwrap_or(0),
                    status.uptime_seconds / 3600,
                    (status.uptime_seconds % 3600) / 60,
                    status.loaded_workspaces,
                    status.active_sessions,
                    status.running_commands.len(),
                    status.memory_rss_mb().unwrap_or(0.0)
                );
                let engines: Vec<&str> = status
                    .detected_engines
                    .iter()
                    .filter(|e| e.as_str() != "generic-lsp")
                    .map(|e| e.split(' ').next().unwrap_or(e))
                    .collect();
                let ver_suffix = match (&status.version, &status.git_commit) {
                    (Some(v), Some(c)) => format!(" (prod-code {v}, commit {c})"),
                    (Some(v), None) => format!(" (prod-code {v})"),
                    (None, Some(c)) => format!(" (commit {c})"),
                    (None, None) => String::new(),
                };
                output_line!("{:<22} engines: {}{}", "", engines.join(", "), ver_suffix);
                let host = status.host.describe();
                if !host.is_empty() {
                    output_line!("{:<22} host: {host}{}", "", host_note(&status.host));
                }
            }
            Err(e) => output_line!("{node:<22} DOWN  {e}"),
        }
    }
    output_line!("────────────────────────────────────────────────────");
    output_line!("Workspace:           {workspace_name}");
    output_line!("Engine needed:       {}", engine.unwrap_or("(any)"));
    if let Some(home) = home {
        output_line!("Home node (hash):    {home}");
    }
    let remembered = prod_code_mcp::cluster::remembered_node(workspace_name);
    if let Some((target, ref reason, notified_sessions)) = rebalanced_target {
        output_line!(
            "Rebalance:           Target selected {target} ({reason}); {notified_sessions} active session(s) notified; completion is not confirmed"
        );
    } else if rebalance {
        output_line!(
            "Rebalance:           No consistent holder/target response; active migration is not reported"
        );
    }
    match remembered {
        Some(node) if nodes.contains(&node) => output_line!("Placed on:           {node}"),
        Some(node) => output_line!("Placed on:           {node} (cached placement)"),
        None => output_line!("Placed on:           (not yet)"),
    }
    Ok(())
}
