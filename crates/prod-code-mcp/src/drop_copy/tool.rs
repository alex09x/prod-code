/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The MCP tool `code_drop`: hands back the copy a checkout has on every node. It runs before
//! and without any workspace-root resolution, sync, placement or handshake, so a deleted
//! checkout, or a server configured for one, still works.

use std::net::SocketAddr;
use std::path::Path;

use anyhow::{Result, bail};

use super::{DropTarget, REPLY_TIMEOUT, drop_everywhere, resolve_key};
use crate::protocol::McpToolCallResult;

/// Runs `code_drop` with `args` (`path`, `key`, `wait_secs`; none names the configured
/// checkout) on every node of the cluster `remote` belongs to.
pub async fn handle_drop(
    remote: SocketAddr,
    root: &Path,
    args: &serde_json::Value,
) -> Result<McpToolCallResult> {
    let mut seeds = crate::cluster::known_cluster_nodes().unwrap_or_default();
    if !seeds.contains(&remote) {
        seeds.push(remote);
    }
    let nodes = cluster_of(&seeds).await;
    drop_on_nodes(&nodes, root, args).await
}

/// The cluster `seeds` lead to.
#[cfg(not(test))]
async fn cluster_of(seeds: &[SocketAddr]) -> Vec<SocketAddr> {
    crate::cluster::discover_nodes(seeds).await
}

/// In this crate's unit tests the cluster is what the seeds' gossip names: the node cache and
/// the remembered placements of the machine running the tests are neither read nor written, so
/// a test's drop never goes to a real gateway the machine happens to know.
#[cfg(test)]
async fn cluster_of(seeds: &[SocketAddr]) -> Vec<SocketAddr> {
    crate::cluster::discover_nodes_with_paths(seeds, None, None).await
}

/// [`handle_drop`] over the nodes already known.
pub async fn drop_on_nodes(
    nodes: &[SocketAddr],
    root: &Path,
    args: &serde_json::Value,
) -> Result<McpToolCallResult> {
    let text = |name: &str| {
        args.get(name)
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
    };
    let target = match (text("path"), text("key")) {
        (Some(_), Some(_)) => bail!("pass `path` or `key`, not both"),
        (Some(path), None) => DropTarget::Path(path.into()),
        (None, Some(key)) => DropTarget::Key(key.to_string()),
        (None, None) => DropTarget::Path(root.to_path_buf()),
    };
    let wait_secs = args.get("wait_secs").and_then(|v| v.as_u64()).unwrap_or(0);
    let key = match resolve_key(&target, root) {
        Ok(key) => key,
        Err(error) => return Ok(McpToolCallResult::error(format!("{error:#}"))),
    };
    let report = drop_everywhere(nodes, &key, wait_secs, REPLY_TIMEOUT).await;
    let rendered = report.render();
    Ok(if report.failed() {
        McpToolCallResult::error(rendered)
    } else {
        McpToolCallResult::text(rendered)
    })
}
