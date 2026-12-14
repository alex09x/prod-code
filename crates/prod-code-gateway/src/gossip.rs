/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use crate::*;

#[cfg(test)]
mod tests;

/// The address this gateway advertises: the bind address when it names a host, otherwise
/// the IPv4 of the interface that routes to the first peer (or to a public address) plus
/// the bind port.
pub(crate) fn detect_advertise_addr(bind: SocketAddr, first_peer: Option<&str>) -> String {
    if !bind.ip().is_unspecified() {
        return bind.to_string();
    }
    let probe = first_peer
        .and_then(|p| p.parse::<SocketAddr>().ok())
        .unwrap_or_else(|| "8.8.8.8:80".parse().unwrap());
    let local_ip = std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| s.connect(probe).and_then(|_| s.local_addr()))
        .map(|a| a.ip())
        .unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    format!("{local_ip}:{}", bind.port())
}

/// Whether a status lists `engine` among its engines (entries look like `swift (sourcekit-lsp)`).
pub(crate) fn cluster_supports_engine(status: &StatusResponse, engine: &str) -> bool {
    status.detected_engines.iter().any(|e| {
        e == engine
            || e.strip_prefix(engine)
                .is_some_and(|rest| rest.starts_with(' '))
    })
}

#[cfg(test)]

/// Handles incoming DNS queries (*.code.internal, _prod-code._tcp) over UDP on port 9401 (Phase 5.2).
pub(crate) async fn handle_gateway_dns_query(buf: &[u8], state: &ServerState) -> Option<Vec<u8>> {
    use prod_code_protocol::discovery::{DiscoveredNode, LoadedWorkspace};
    use prod_code_protocol::dns::handle_dns_packet;

    let own_advertise = state.advertise.read().await.clone();
    let own_addr: SocketAddr = own_advertise.parse().ok()?;
    let own_engines: Vec<String> = state
        .advertised_engines()
        .iter()
        .map(|e| e.split(' ').next().unwrap_or(e).to_string())
        .collect();
    let status = state.status().await;
    let ws_summary = state.workspace_manager.loaded_summary().await;
    let own_workspaces: Vec<LoadedWorkspace> = ws_summary
        .into_iter()
        .map(|(name, engine, sessions)| LoadedWorkspace {
            name,
            engine,
            sessions: sessions as u32,
        })
        .collect();

    let mut nodes = vec![DiscoveredNode {
        addr: own_addr,
        engines: own_engines,
        rss_mb: status.memory_rss_bytes.unwrap_or(0) / (1024 * 1024),
        load_per_cpu: status.load_per_cpu().unwrap_or(0.0),
        cpus: status.cpu_count.unwrap_or(0) as u32,
        mem_total_mb: status.host.memory_total_bytes.unwrap_or(0) / (1024 * 1024),
        mem_avail_mb: status.host.memory_available_bytes.unwrap_or(0) / (1024 * 1024),
        sessions: state
            .active_sessions
            .load(std::sync::atomic::Ordering::Relaxed) as u32,
        workspaces: own_workspaces,
        nonce: None,
    }];

    let cluster = state.cluster.read().await;
    for entry in cluster.values() {
        if entry.last_seen.elapsed() < std::time::Duration::from_secs(30) {
            if let Ok(addr) = entry.gossip.addr.parse::<SocketAddr>() {
                let eng: Vec<String> = entry
                    .gossip
                    .status
                    .detected_engines
                    .iter()
                    .map(|en| en.split(' ').next().unwrap_or(en).to_string())
                    .collect();
                let peer_workspaces: Vec<LoadedWorkspace> = entry
                    .gossip
                    .workspaces
                    .iter()
                    .map(|w| LoadedWorkspace {
                        name: w.name.clone(),
                        engine: w.engine.clone(),
                        sessions: w.sessions as u32,
                    })
                    .collect();
                nodes.push(DiscoveredNode {
                    addr,
                    engines: eng,
                    rss_mb: entry.gossip.status.memory_rss_bytes.unwrap_or(0) / (1024 * 1024),
                    load_per_cpu: entry.gossip.status.load_per_cpu().unwrap_or(0.0),
                    cpus: entry.gossip.status.cpu_count.unwrap_or(0) as u32,
                    mem_total_mb: entry.gossip.status.host.memory_total_bytes.unwrap_or(0)
                        / (1024 * 1024),
                    mem_avail_mb: entry.gossip.status.host.memory_available_bytes.unwrap_or(0)
                        / (1024 * 1024),
                    sessions: entry
                        .gossip
                        .workspaces
                        .iter()
                        .map(|w| w.sessions as u32)
                        .sum(),
                    workspaces: peer_workspaces,
                    nonce: None,
                });
            }
        }
    }
    drop(cluster);

    nodes.sort_by_key(|n| n.addr);
    handle_dns_packet(buf, &nodes)
}

#[cfg(test)]

/// Build a peer's discovery announce line from its gossip data with optional challenge nonce echo.
pub(crate) fn build_peer_announce(
    entry: &PeerEntry,
    token: Option<&str>,
    nonce: Option<&str>,
) -> String {
    use prod_code_protocol::discovery;
    let eng = entry
        .gossip
        .status
        .detected_engines
        .iter()
        .map(|en| en.split(' ').next().unwrap_or(en).to_string())
        .collect::<Vec<_>>()
        .join(",");
    let workspaces: Vec<(String, String, u32)> = entry
        .gossip
        .workspaces
        .iter()
        .map(|w| (w.name.clone(), w.engine.clone(), w.sessions as u32))
        .collect();
    discovery::format_node_line_with_nonce(
        &entry.gossip.addr,
        &eng,
        entry.gossip.status.memory_rss_bytes.unwrap_or(0) / (1024 * 1024),
        entry.gossip.status.load_per_cpu().unwrap_or(0.0),
        entry.gossip.status.cpu_count.unwrap_or(0) as u32,
        entry.gossip.status.host.memory_total_bytes.unwrap_or(0) / (1024 * 1024),
        entry.gossip.status.host.memory_available_bytes.unwrap_or(0) / (1024 * 1024),
        entry
            .gossip
            .workspaces
            .iter()
            .map(|w| w.sessions as u32)
            .sum::<u32>(),
        &workspaces,
        token,
        nonce,
    )
}
