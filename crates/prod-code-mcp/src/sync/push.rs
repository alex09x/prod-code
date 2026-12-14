/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use crate::sync::cache::{
    PROBED_NODES, clear_sync_cache_for, resend_lost_files, workspace_sync_lock,
};
use crate::sync::entry::{sync_batches, sync_file_entry};
use crate::sync::plan::{commit_workspace_sync, prepare_workspace_sync_for};
use crate::sync::read::read_file_or_contained_symlink;
use crate::sync::types::WorkspaceIdentity;
use crate::sync::types::{RoundResult, SYNC_BATCH_BYTES, SyncOutcome, set_active_sync_stage};
use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{
    AnyStream, FileDelta, ProdCodeCodec, SyncProbeRequest, SyncRequest, WireMessage,
};
use std::collections::HashSet;
use std::path::Path;
use tokio::time::Duration;
use tokio_util::codec::Framed;

async fn wait_for_message<T>(
    framed: &mut Framed<AnyStream, ProdCodeCodec>,
    what: &str,
    pick: impl Fn(WireMessage) -> Option<T>,
) -> Result<T> {
    let timeout_secs = if what.contains("probe") { 30 } else { 180 };
    wait_for_message_within(framed, what, Duration::from_secs(timeout_secs), pick).await
}

async fn wait_for_message_within<T>(
    framed: &mut Framed<AnyStream, ProdCodeCodec>,
    what: &str,
    limit: Duration,
    pick: impl Fn(WireMessage) -> Option<T>,
) -> Result<T> {
    wait_for_message_capped(framed, what, limit, MAX_SYNC_WAIT, pick).await
}

/// The longest a sync or probe is waited for while the gateway keeps sending keepalives.
const MAX_SYNC_WAIT: Duration = Duration::from_secs(15 * 60);

/// Waits until `limit` passes with no frame at all, or `cap` in total. A gateway that is still
/// working, seeding a new worktree's copy say, sends keepalives meanwhile (#1164).
async fn wait_for_message_capped<T>(
    framed: &mut Framed<AnyStream, ProdCodeCodec>,
    what: &str,
    limit: Duration,
    cap: Duration,
    pick: impl Fn(WireMessage) -> Option<T>,
) -> Result<T> {
    let started = tokio::time::Instant::now();
    let mut deadline = started + limit;
    // Says where it waited and what is known, so a stuck node is not mistaken for a lost
    // upload (#1143).
    let node = gateway_node(framed);
    let timed_out = || {
        anyhow::anyhow!(
            "timed out after {}s waiting for {what} from gateway {node}; files sent \
             before the timeout may already be on that node. Retry the command; if it times \
             out again, check the node with `prod-code status`",
            started.elapsed().as_secs()
        )
    };
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(timed_out());
        }
        match tokio::time::timeout(remaining, framed.next()).await {
            Ok(Some(Ok(WireMessage::LspPayload(_)))) | Ok(Some(Ok(WireMessage::Pong))) => {
                deadline = (tokio::time::Instant::now() + limit).min(started + cap);
            }
            Ok(Some(Ok(WireMessage::Disconnect { reason }))) => {
                anyhow::bail!("gateway disconnected while waiting for {what}: {reason}")
            }
            Ok(Some(Ok(msg))) => match pick(msg) {
                Some(value) => return Ok(value),
                None => anyhow::bail!("unexpected message while waiting for {what}"),
            },
            Ok(Some(Err(e))) => anyhow::bail!("frame decode error while waiting for {what}: {e}"),
            Ok(None) => anyhow::bail!("gateway closed connection while waiting for {what}"),
            Err(_) => return Err(timed_out()),
        }
    }
}

/// Brings the gateway's copy of `root` up to date on an open, not yet handshaken connection.
///
/// First contact (no recorded base) sends a manifest probe so the gateway can seed the
/// workspace from the origin repository's copy and report only the files it still lacks;
/// later rounds send the watermark delta. The watermark is committed once the gateway has
/// acknowledged the uploads.
pub async fn push_workspace_sync(
    framed: &mut Framed<AnyStream, ProdCodeCodec>,
    root: &Path,
    identity: &WorkspaceIdentity,
    subpath: Option<&Path>,
) -> Result<SyncOutcome> {
    push_workspace_sync_with_progress(framed, root, identity, subpath, &mut |_| {}).await
}

/// Pushes incremental workspace changes over an already-handshaken session stream via
/// `SyncRequest` without sending pre-handshake `SyncProbeRequest` frames.
pub async fn push_session_sync(
    framed: &mut Framed<AnyStream, ProdCodeCodec>,
    root: &Path,
    identity: &WorkspaceIdentity,
) -> Result<SyncOutcome> {
    push_workspace_sync_inner(framed, root, identity, None, false, &mut |_| {}).await
}

/// Like `push_workspace_sync`, with the current pre-flight phase exposed to exec callers.
pub async fn push_workspace_sync_with_progress(
    framed: &mut Framed<AnyStream, ProdCodeCodec>,
    root: &Path,
    identity: &WorkspaceIdentity,
    subpath: Option<&Path>,
    on_phase: &mut (dyn FnMut(&'static str) + Send),
) -> Result<SyncOutcome> {
    push_workspace_sync_inner(framed, root, identity, subpath, true, on_phase).await
}

async fn push_workspace_sync_inner(
    framed: &mut Framed<AnyStream, ProdCodeCodec>,
    root: &Path,
    identity: &WorkspaceIdentity,
    subpath: Option<&Path>,
    allow_probe: bool,
    on_phase: &mut (dyn FnMut(&'static str) + Send),
) -> Result<SyncOutcome> {
    const MAX_RESET_RETRIES: usize = 2;
    let mut report_phase = |phase: &'static str| {
        set_active_sync_stage(Some(phase));
        on_phase(phase);
    };
    let result = async {
        report_phase("waiting for local workspace sync lock");
        let sync_lock = workspace_sync_lock(root, &gateway_node(framed));
        let _sync_guard = sync_lock.lock().await;
        let mut resets = 0;
        loop {
            let mut outcome = match push_sync_round(
                framed,
                root,
                identity,
                subpath,
                allow_probe,
                &mut report_phase,
            )
            .await?
            {
                RoundResult::Success(outcome) => outcome,
                RoundResult::NeedsFullResync => {
                    resets += 1;
                    if resets > MAX_RESET_RETRIES {
                        anyhow::bail!(
                            "gateway workspace reset loop detected: server workspace remains fresh after resync for {}",
                            identity.name
                        );
                    }
                    continue;
                }
            };

            // The gateway removed files a command changed after its client left and it could not put
            // back (#262). They go in one more round on this connection, so that what runs next sees
            // the checkout's version of them; a second report waits for the next sync.
            if !outcome.stale_paths.is_empty() {
                resend_lost_files(root, &gateway_node(framed), &outcome.stale_paths);
                match push_sync_round(
                    framed,
                    root,
                    identity,
                    subpath,
                    allow_probe,
                    &mut report_phase,
                )
                .await?
                {
                    RoundResult::Success(again) => {
                        outcome.files_updated += again.files_updated;
                        outcome.files_deleted += again.files_deleted;
                        outcome.bytes_transferred += again.bytes_transferred;
                        outcome.changed_paths.extend(again.changed_paths);
                        outcome.stale_paths = again.stale_paths;
                        outcome.omitted = again.omitted;
                        // Still not written though sent again: what runs next would see the node's
                        // old copy. The sync fails, and the next one sends them again (#1475).
                        // A sync of one subpath sends nothing outside it.
                        let scope = crate::sync::filter_path::SyncPathFilter::new(root, subpath)?;
                        let unwritten: Vec<String> = outcome
                            .stale_paths
                            .iter()
                            .filter(|p| {
                                scope.includes(p) && !crate::sync::git::is_nested_repository(p)
                            })
                            .cloned()
                            .collect();
                        if !unwritten.is_empty() {
                            resend_lost_files(root, &gateway_node(framed), &unwritten);
                            anyhow::bail!(
                                "the node could not write {} file(s) of {} though they were sent \
                                 again: {}; nothing runs against its old copy of them. Check the \
                                 node's free space with `prod-code status`; the next sync sends them \
                                 again",
                                unwritten.len(),
                                identity.name,
                                unwritten.join(", ")
                            );
                        }
                    }
                    RoundResult::NeedsFullResync => {
                        resets += 1;
                        if resets > MAX_RESET_RETRIES {
                            anyhow::bail!(
                                "gateway workspace reset loop detected: server workspace remains fresh after resync for {}",
                                identity.name
                            );
                        }
                        continue;
                    }
                }
            }
            super::receipt::remember(root, identity);
            return Ok(outcome);
        }
    }
    .await;
    set_active_sync_stage(None);
    result
}

/// The `host:port` of the gateway on the other end of `framed`, which keys its watermark.
pub fn gateway_node(framed: &Framed<AnyStream, ProdCodeCodec>) -> String {
    framed
        .get_ref()
        .peer_addr()
        .map(|addr| addr.to_string())
        .unwrap_or_default()
}

async fn push_sync_round(
    framed: &mut Framed<AnyStream, ProdCodeCodec>,
    root: &Path,
    identity: &WorkspaceIdentity,
    subpath: Option<&Path>,
    allow_probe: bool,
    on_phase: &mut (dyn FnMut(&'static str) + Send),
) -> Result<RoundResult> {
    on_phase("preparing workspace sync");
    let node = gateway_node(framed);
    let mut plan = prepare_workspace_sync_for(root, &node, subpath)?;
    let root_str = root.to_string_lossy().to_string();
    let mut symlinks = subpath
        .is_none()
        .then(|| super::git_symlink::tracked_symlink_manifest(root))
        .flatten();
    let requires_symlink_support = symlinks.as_ref().is_some_and(|links| !links.is_empty());
    if let Some(links) = &symlinks {
        plan.files
            .retain(|file| !super::git_symlink::is_alias_path(&file.relative_path, links));
        plan.state
            .files
            .retain(|path, _| !super::git_symlink::is_alias_path(path, links));
        plan.state
            .resend
            .retain(|path| !super::git_symlink::is_alias_path(path, links));
        plan.state
            .include_paths
            .retain(|path| !super::git_symlink::is_alias_path(path, links));
    }
    let symlink_paths: HashSet<String> = symlinks
        .as_ref()
        .into_iter()
        .flatten()
        .map(|link| link.relative_path.clone())
        .collect();
    let mut outcome = SyncOutcome {
        planned: plan.files.len(),
        omitted: std::mem::take(&mut plan.omitted),
        ..SyncOutcome::default()
    };

    let canonical_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let is_first_contact = subpath.is_none()
        && !PROBED_NODES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&(canonical_root.clone(), node.clone()));
    let needs_probe = allow_probe && (plan.initial || is_first_contact);

    let mut uploading_full_manifest = !needs_probe
        && subpath.is_none()
        && !plan.state.files.is_empty()
        && plan.state.files.keys().all(|rel| {
            plan.files
                .iter()
                .any(|f| &f.relative_path == rel && f.content.is_some())
        });
    if needs_probe {
        on_phase("waiting for sync probe response");
        let probed_manifest = plan.manifest();
        framed
            .send(WireMessage::SyncProbeRequest(SyncProbeRequest {
                client_workspace_root: root_str.clone(),
                base_workspace_name: Some(identity.name.clone()),
                seed_from: identity.base.clone(),
                files: probed_manifest.clone(),
            }))
            .await?;
        let probe = wait_for_message(framed, "sync probe response", |m| match m {
            WireMessage::SyncProbeResponse(r) => Some(r),
            _ => None,
        })
        .await?;
        outcome.probed = true;
        outcome.seeded = probe.seeded;
        outcome.files_deleted += probe.files_deleted;
        outcome.server_workspace_root = probe.server_workspace_root;
        let keep: HashSet<String> = probe.missing.into_iter().collect();
        uploading_full_manifest = !probe.seeded
            && !probed_manifest.is_empty()
            && probed_manifest
                .iter()
                .all(|f| keep.contains(&f.relative_path));
        plan.retain_uploads(&keep);
        let existing: HashSet<String> =
            plan.files.iter().map(|f| f.relative_path.clone()).collect();
        for missing_rel in &keep {
            if symlinks
                .as_ref()
                .is_some_and(|links| super::git_symlink::is_alias_path(missing_rel, links))
            {
                continue;
            }
            if !existing.contains(missing_rel) {
                let full = canonical_root.join(missing_rel);
                if let Ok(Some((content, is_exec, meta))) =
                    read_file_or_contained_symlink(&full, &canonical_root, missing_rel)
                {
                    let entry = sync_file_entry(&meta, &content);
                    plan.state.files.insert(missing_rel.clone(), entry);
                    plan.files.push(FileDelta {
                        relative_path: missing_rel.clone(),
                        content: Some(content),
                        is_executable: is_exec,
                    });
                }
            }
        }
        let uploaded_set: HashSet<&str> = plan
            .files
            .iter()
            .map(|f| f.relative_path.as_str())
            .collect();
        uploading_full_manifest &= probed_manifest
            .iter()
            .all(|f| uploaded_set.contains(f.relative_path.as_str()));
    }

    // An empty delta is still sent on later rounds: the gateway's answer tells whether its
    // copy of the workspace still exists, so a pruned or never-seen node is caught here
    // instead of failing the query or command that follows.
    // A first sync with nothing to upload and no tracked symlink has nothing to tell the gateway;
    // an empty manifest still goes out on later rounds, where it removes links that are gone.
    if !plan.files.is_empty() || !plan.initial || !allow_probe || requires_symlink_support {
        let files = std::mem::take(&mut plan.files);
        outcome.changed_paths = files.iter().map(|f| f.relative_path.clone()).collect();
        let mut batches = sync_batches(files, SYNC_BATCH_BYTES);
        if batches.is_empty() && symlinks.is_some() && (requires_symlink_support || !plan.initial) {
            batches.push(Vec::new());
        }
        for (i, files) in batches.into_iter().enumerate() {
            on_phase("uploading workspace sync batch");
            framed
                .send(WireMessage::SyncRequest(SyncRequest {
                    client_workspace_root: root_str.clone(),
                    files,
                    symlinks: if i == 0 { symlinks.take() } else { None },
                    clean_others: false,
                    base_workspace_name: Some(identity.name.clone()),
                }))
                .await?;
            on_phase("waiting for workspace sync acknowledgement");
            let resp = wait_for_message(framed, "sync response", |m| match m {
                WireMessage::SyncResponse(r) => Some(r),
                _ => None,
            })
            .await
            .context("workspace sync was not acknowledged")?;
            let symlink_acknowledged = resp
                .stale_paths
                .iter()
                .any(|path| path == prod_code_protocol::messages::sync::SYNC_SYMLINKS_ACK);
            if i == 0 && requires_symlink_support && !symlink_acknowledged {
                anyhow::bail!(
                    "gateway does not support tracked symlink sync; upgrade the gateway before running commands in this workspace"
                );
            }
            // A link the gateway will not create (an absolute target, or one leaving the tree) is
            // left out, as such links always were; it must not stop every command in the
            // workspace.
            if i == 0 {
                for path in resp
                    .stale_paths
                    .iter()
                    .filter(|path| symlink_paths.contains(*path))
                {
                    tracing::warn!(
                        symlink = %path,
                        "gateway did not sync a tracked symlink; check its target and parent path"
                    );
                }
            }
            if resp.workspace_was_fresh && !(i == 0 && uploading_full_manifest) {
                // The server directory was reset behind our watermark (or between probe and
                // upload): forget it and start over with a manifest probe on the same connection.
                tracing::warn!(
                    workspace = %identity.name,
                    "gateway workspace was reset; resyncing the full tree"
                );
                clear_sync_cache_for(root, &node);
                return Ok(RoundResult::NeedsFullResync);
            }
            outcome.files_updated += resp.files_updated;
            outcome.files_deleted += resp.files_deleted;
            outcome.bytes_transferred += resp.bytes_transferred;
            outcome.server_workspace_root = resp.server_workspace_root;
            // Each answer carries the gateway's whole stale set, failed writes included: the last
            // one is current, and a file an earlier answer named that a later batch delivered is
            // not stale any more (#1475).
            outcome.stale_paths = resp
                .stale_paths
                .into_iter()
                .filter(|path| path != prod_code_protocol::messages::sync::SYNC_SYMLINKS_ACK)
                .filter(|path| !symlink_paths.contains(path))
                .collect();
        }
    }

    commit_workspace_sync(root, &plan);
    if subpath.is_none() {
        PROBED_NODES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((canonical_root, node));
    }
    Ok(RoundResult::Success(outcome))
}

#[cfg(test)]
#[path = "push_tests.rs"]
mod tests;
