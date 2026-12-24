/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::artifact_transfer::Transfer;
use anyhow::Result;
use prod_code_protocol::FileDelta;
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};

pub struct PullOutcome {
    pub node: SocketAddr,
    pub server_workspace_root: String,
    pub files: Vec<String>,
}

/// Pull from an explicit node. Never redirect or sync: ignored artifacts belong to that copy.
pub async fn pull_remote_files_from(
    placement: &crate::cluster::PlacementStore,
    remote: SocketAddr,
    root: &Path,
    files: &[PathBuf],
) -> Result<PullOutcome> {
    let root = std::fs::canonicalize(root)?;
    let identity = super::workspace_identity(&root);
    let policy = crate::cluster::policy_for_root(&root)?;
    policy.check(remote, "pulling artifacts")?;
    let mut transfer = Transfer::open(remote, &root, &policy, identity.name.clone()).await?;
    let mut pulled = Vec::new();
    for path in files {
        let relative = if path.is_absolute() {
            path.strip_prefix(&root)?
        } else {
            path.as_path()
        };
        anyhow::ensure!(
            !relative.as_os_str().is_empty()
                && relative
                    .components()
                    .all(|c| matches!(c, Component::Normal(_))),
            "pull path must be inside the checkout: {}",
            path.display()
        );
        let name = relative.to_string_lossy().into_owned();
        let file = transfer
            .file(&name, |copy, error| {
                let exec_node = crate::exec::last_exec_node(placement, &root)
                    .filter(|node| policy.allows(*node))
                    .unwrap_or(remote);
                anyhow::anyhow!(
                    "failed to pull {name} on node {remote}, copy {copy}: {error}. Check the node printed by prod-code exec; retry with prod-code --remote {exec_node} pull {name} (MCP: code_pull remote={exec_node})"
                )
            })
            .await?;
        // Refuse local symlinks too: a remote artifact must never overwrite a host file.
        let target = root.join(relative);
        for ancestor in target.ancestors().take_while(|p| *p != root) {
            if let Ok(metadata) = std::fs::symlink_metadata(ancestor) {
                anyhow::ensure!(
                    !metadata.file_type().is_symlink(),
                    "pull destination contains a symlink: {}",
                    ancestor.display()
                );
            }
        }
        pulled.push(FileDelta {
            relative_path: name,
            content: Some(file.bytes),
            is_executable: file.executable,
        });
    }
    let copy = transfer.copy.clone();
    transfer.finish().await;
    let files = super::apply_pulled_files_for(&root, &remote.to_string(), &pulled)?;
    Ok(PullOutcome {
        node: remote,
        server_workspace_root: copy,
        files,
    })
}
