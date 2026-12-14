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
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Result, anyhow};
use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{
    ClusterResponse, ForgetPeerRequest, ForgetPeerResponse, MetricsRequest, MetricsResponse,
    PlaceRequest, PlaceResponse, ProdCodeCodec, StatusResponse, WireMessage,
};
use serde::{Deserialize, Serialize};
use tokio_util::codec::Framed;

use super::placement::{load_placement, placement_path, save_placement};
use super::routing::PROBE_TIMEOUT;


/// Asks one node for the cluster as it sees it (gossip view).
pub async fn cluster_view(addr: SocketAddr) -> Result<ClusterResponse> {
    let stream = tokio::time::timeout(PROBE_TIMEOUT, prod_code_protocol::transport::connect(addr))
        .await
        .map_err(|_| anyhow!("connect timed out"))??;
    let mut framed = Framed::new(stream, ProdCodeCodec::new());
    framed.send(WireMessage::ClusterRequest).await?;
    match tokio::time::timeout(Duration::from_secs(3), framed.next()).await {
        Ok(Some(Ok(WireMessage::ClusterResponse(view)))) => Ok(view),
        Ok(Some(Ok(other))) => Err(anyhow!("unexpected reply: {other:?}")),
        Ok(Some(Err(e))) => Err(anyhow!("decode error: {e}")),
        Ok(None) => Err(anyhow!("connection closed")),
        Err(_) => Err(anyhow!("cluster view timed out")),
    }
}

/// Asks one node where `workspace_name` (needing `engine`, and a node running `os`) should be
/// placed.
pub async fn ask_placement(
    addr: SocketAddr,
    workspace_name: &str,
    engine: Option<&str>,
    os: Option<&str>,
) -> Result<PlaceResponse> {
    ask_placement_opt(addr, workspace_name, engine, os, false).await
}

/// Asks one node where `workspace_name` should be placed, optionally rebalancing active workloads (Phase 5.3).
pub async fn ask_placement_opt(
    addr: SocketAddr,
    workspace_name: &str,
    engine: Option<&str>,
    os: Option<&str>,
    rebalance_active: bool,
) -> Result<PlaceResponse> {
    let stream = tokio::time::timeout(PROBE_TIMEOUT, prod_code_protocol::transport::connect(addr))
        .await
        .map_err(|_| anyhow!("connect timed out"))??;
    let mut framed = Framed::new(stream, ProdCodeCodec::new());
    framed
        .send(WireMessage::PlaceRequest(PlaceRequest {
            workspace_name: workspace_name.to_string(),
            engine: engine.map(String::from),
            os: os.map(String::from),
            rebalance_active,
        }))
        .await?;
    match tokio::time::timeout(Duration::from_secs(3), framed.next()).await {
        Ok(Some(Ok(WireMessage::PlaceResponse(resp)))) => Ok(resp),
        Ok(Some(Ok(other))) => Err(anyhow!("unexpected reply: {other:?}")),
        Ok(Some(Err(e))) => Err(anyhow!("decode error: {e}")),
        Ok(None) => Err(anyhow!("connection closed")),
        Err(_) => Err(anyhow!("placement timed out")),
    }
}

/// Previews an active rebalance without causing the gateway to redirect current sessions.
pub async fn ask_placement_preview(
    addr: SocketAddr,
    workspace_name: &str,
    engine: Option<&str>,
    os: Option<&str>,
) -> Result<PlaceResponse> {
    let stream = tokio::time::timeout(PROBE_TIMEOUT, prod_code_protocol::transport::connect(addr))
        .await
        .map_err(|_| anyhow!("connect timed out"))??;
    let mut framed = Framed::new(stream, ProdCodeCodec::new());
    framed
        .send(WireMessage::PlacePreviewRequest(PlaceRequest {
            workspace_name: workspace_name.to_string(),
            engine: engine.map(String::from),
            os: os.map(String::from),
            rebalance_active: true,
        }))
        .await?;
    match tokio::time::timeout(Duration::from_secs(3), framed.next()).await {
        Ok(Some(Ok(WireMessage::PlacePreviewResponse(resp)))) => Ok(resp),
        Ok(Some(Ok(other))) => Err(anyhow!("unexpected reply: {other:?}")),
        Ok(Some(Err(e))) => Err(anyhow!("decode error: {e}")),
        Ok(None) => Err(anyhow!("connection closed")),
        Err(_) => Err(anyhow!("placement preview timed out")),
    }
}

pub(crate) fn cluster_cache_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".local/share/prod_code/cluster.json"))
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct ClusterCache {
    #[serde(default)]
    pub(crate) nodes: Vec<String>,
}

/// Only explicit endpoints participate. Old placements cannot enroll a worker.
pub async fn discover_nodes(seeds: &[SocketAddr]) -> Vec<SocketAddr> {
    discover_nodes_with_paths(seeds, None, None).await
}

pub async fn discover_nodes_with_paths(
    seeds: &[SocketAddr],
    _placement_file: Option<&Path>,
    _cache_file: Option<&Path>,
) -> Vec<SocketAddr> {
    let mut nodes = Vec::new();
    for addr in seeds {
        if !nodes.contains(addr) {
            nodes.push(*addr);
        }
    }
    nodes
}

/// Removes `addr` from what this machine remembers of the cluster: the node cache and the nodes
/// checkouts were last placed on. Without it the next `prod-code cluster` reads the address back
/// from the cache and lists it as down again (#1973).
pub fn forget_local(addr: &str) {
    forget_local_at(
        addr,
        placement_path().as_deref(),
        cluster_cache_path().as_deref(),
    );
}

pub(crate) fn forget_local_at(
    addr: &str,
    placement_file: Option<&Path>,
    cache_file: Option<&Path>,
) {
    if let Some(path) = cache_file
        && let Ok(bytes) = std::fs::read(path)
        && let Ok(mut cache) = serde_json::from_slice::<ClusterCache>(&bytes)
    {
        let before = cache.nodes.len();
        cache.nodes.retain(|n| n != addr);
        if cache.nodes.len() < before
            && let Ok(bytes) = serde_json::to_vec_pretty(&cache)
        {
            let _ = std::fs::write(path, bytes);
        }
    }
    if let Some(path) = placement_file {
        let mut placement = load_placement(path);
        let before = placement.workspaces.len();
        placement
            .workspaces
            .retain(|_, node| node.to_string() != addr);
        if placement.workspaces.len() < before {
            save_placement(path, &placement);
        }
    }
}

/// Asks one node to forget the peer address `forget` and to tell the other nodes to (#1973).
pub async fn forget_peer(addr: SocketAddr, forget: &str) -> Result<ForgetPeerResponse> {
    let stream = tokio::time::timeout(PROBE_TIMEOUT, prod_code_protocol::transport::connect(addr))
        .await
        .map_err(|_| anyhow!("connect timed out"))??;
    let mut framed = Framed::new(stream, ProdCodeCodec::new());
    framed
        .send(WireMessage::ForgetPeerRequest(ForgetPeerRequest {
            addr: forget.to_string(),
            propagate: true,
        }))
        .await?;
    // Every other node is asked in turn, each within its own few seconds.
    match tokio::time::timeout(Duration::from_secs(30), framed.next()).await {
        Ok(Some(Ok(WireMessage::ForgetPeerResponse(r)))) => Ok(r),
        Ok(Some(Ok(other))) => Err(anyhow!("unexpected reply: {other:?}")),
        Ok(Some(Err(e))) => Err(anyhow!("decode error: {e}")),
        Ok(None) => Err(anyhow!(
            "connection closed (a gateway older than this client cannot decode the request)"
        )),
        Err(_) => Err(anyhow!("forget timed out")),
    }
}

/// Asks one node for its usage metrics over the last `since_secs` (0 = all it holds).
pub async fn node_metrics(addr: SocketAddr, since_secs: u64) -> Result<MetricsResponse> {
    let stream = tokio::time::timeout(PROBE_TIMEOUT, prod_code_protocol::transport::connect(addr))
        .await
        .map_err(|_| anyhow!("connect timed out"))??;
    let mut framed = Framed::new(stream, ProdCodeCodec::new());
    framed
        .send(WireMessage::MetricsRequest(MetricsRequest { since_secs }))
        .await?;
    match tokio::time::timeout(Duration::from_secs(10), framed.next()).await {
        Ok(Some(Ok(WireMessage::MetricsResponse(m)))) => Ok(m),
        Ok(Some(Ok(other))) => Err(anyhow!("unexpected reply: {other:?}")),
        Ok(Some(Err(e))) => Err(anyhow!("decode error: {e}")),
        Ok(None) => Err(anyhow!("connection closed")),
        Err(_) => Err(anyhow!("metrics timed out")),
    }
}

/// Asks one node for its status.
pub async fn node_status(addr: SocketAddr) -> Result<StatusResponse> {
    let stream = tokio::time::timeout(PROBE_TIMEOUT, prod_code_protocol::transport::connect(addr))
        .await
        .map_err(|_| anyhow!("connect timed out"))??;
    let mut framed = Framed::new(stream, ProdCodeCodec::new());
    framed.send(WireMessage::StatusRequest).await?;
    match tokio::time::timeout(Duration::from_secs(3), framed.next()).await {
        Ok(Some(Ok(WireMessage::StatusResponse(status)))) => Ok(status),
        Ok(Some(Ok(other))) => Err(anyhow!("unexpected reply: {other:?}")),
        Ok(Some(Err(e))) => Err(anyhow!("decode error: {e}")),
        Ok(None) => Err(anyhow!("connection closed")),
        Err(_) => Err(anyhow!("status timed out")),
    }
}
