/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Confirms that a node a run moved to holds the client's workspace before the run starts there.
//! A node that refused a run for disk space may have left its copy behind the checkout, and the
//! moved run must not be judged against that copy.

use super::gateway_node;
use super::wait::wait_for_message;
use crate::sync::cache::{load_sync_cache_for, resend_lost_files};
use crate::sync::entry::sync_batches;
use crate::sync::read::read_file_or_contained_symlink;
use crate::sync::types::{SYNC_BATCH_BYTES, WorkspaceIdentity, manifest_of};
use anyhow::Result;
use futures_util::SinkExt;
use prod_code_protocol::{
    AnyStream, FileDelta, FileStamp, ProdCodeCodec, SyncProbeRequest, SyncRequest, WireMessage,
};
use std::path::Path;
use tokio_util::codec::Framed;

/// Probes the node on `framed` with the watermark recorded for it, sends the files it reports
/// missing or stale from the checkout, and probes again. A node still holding other content
/// fails the call and names the stale copy; those files are sent again by the next sync to it.
pub async fn confirm_node_mirror(
    framed: &mut Framed<AnyStream, ProdCodeCodec>,
    root: &Path,
    identity: &WorkspaceIdentity,
) -> Result<()> {
    let node = gateway_node(framed);
    let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let root_str = root.to_string_lossy().to_string();
    let manifest = manifest_of(&load_sync_cache_for(&canonical, &node).files);
    let missing = probe(framed, &root_str, identity, &manifest).await?;
    if missing.is_empty() {
        return Ok(());
    }
    send_missing(framed, &canonical, &root_str, identity, &missing).await?;
    let still = probe(framed, &root_str, identity, &manifest).await?;
    if still.is_empty() {
        return Ok(());
    }
    resend_lost_files(root, &node, &still);
    anyhow::bail!(
        "the stale mirror on node {node} could not be brought up to the checkout of {}: {} file(s) \
         still differ there ({}). The run was moved to this node and not started, so nothing ran \
         against its outdated copy. Check the node with `prod-code status` and retry",
        identity.name,
        still.len(),
        still.join(", ")
    )
}

/// The paths the node reports missing or holding other content than `manifest` describes.
async fn probe(
    framed: &mut Framed<AnyStream, ProdCodeCodec>,
    root_str: &str,
    identity: &WorkspaceIdentity,
    manifest: &[FileStamp],
) -> Result<Vec<String>> {
    framed
        .send(WireMessage::SyncProbeRequest(SyncProbeRequest {
            client_workspace_root: root_str.to_string(),
            base_workspace_name: Some(identity.name.clone()),
            seed_from: None,
            files: manifest.to_vec(),
        }))
        .await?;
    let probe = wait_for_message(framed, "sync probe response", |m| match m {
        WireMessage::SyncProbeResponse(r) => Some(r),
        _ => None,
    })
    .await?;
    Ok(probe.missing)
}

/// Sends the checkout's current content of each path (or its deletion) and waits for each batch
/// to be acknowledged. A path that cannot be read as a regular file is left for the re-probe.
async fn send_missing(
    framed: &mut Framed<AnyStream, ProdCodeCodec>,
    canonical: &Path,
    root_str: &str,
    identity: &WorkspaceIdentity,
    missing: &[String],
) -> Result<()> {
    let mut files = Vec::new();
    for rel in missing {
        let full = canonical.join(rel);
        if full.symlink_metadata().is_err() {
            files.push(FileDelta {
                relative_path: rel.clone(),
                content: None,
                is_executable: false,
            });
        } else if let Ok(Some((content, is_executable, _))) =
            read_file_or_contained_symlink(&full, canonical, rel)
        {
            files.push(FileDelta {
                relative_path: rel.clone(),
                content: Some(content),
                is_executable,
            });
        }
    }
    for batch in sync_batches(files, SYNC_BATCH_BYTES)
        .into_iter()
        .filter(|batch| !batch.is_empty())
    {
        framed
            .send(WireMessage::SyncRequest(SyncRequest {
                client_workspace_root: root_str.to_string(),
                files: batch,
                symlinks: None,
                clean_others: false,
                base_workspace_name: Some(identity.name.clone()),
            }))
            .await?;
        wait_for_message(framed, "sync response", |m| match m {
            WireMessage::SyncResponse(r) => Some(r),
            _ => None,
        })
        .await?;
    }
    Ok(())
}
