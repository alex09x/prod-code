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

use anyhow::Result;
use futures_util::SinkExt;
use prod_code_protocol::{ExecRequest, RemoteExecRequest, RemoteExecStream, WireMessage};

use super::admission::{Started, start};
use super::destination::Destination;
use super::layout::rust_formatter;
use super::limits::{IdleOutcome, TimeLimits};
use super::progress::Prepared;
use super::types::{PolyglotRemoteOutcome, RemoteOutcome};
use super::writeback::Writeback;
use crate::sync::{WorkspaceIdentity, workspace_identity};

/// Runs `command` in the server copy of `root`, calling `on_output(is_stderr, bytes)` for
/// every chunk as it arrives. With `pull_changes`, files the command created, changed or
/// deleted on the server are written back into the checkout and recorded in the watermark.
#[allow(clippy::too_many_arguments)]
pub async fn run_remote(
    remote: SocketAddr,
    root: &Path,
    subdir: Option<&str>,
    command: Vec<String>,
    env: Vec<(String, String)>,
    limits: impl Into<TimeLimits>,
    pull_changes: bool,
    on_output: impl FnMut(bool, &[u8]),
) -> Result<RemoteOutcome> {
    run_remote_rooted(
        remote,
        root,
        subdir,
        command,
        env,
        limits,
        pull_changes,
        |_| {},
        on_output,
    )
    .await
}

/// [`run_remote`], telling `on_root` where the workspace's copy lives on the node before the
/// command's first output, so streamed paths can be made local as they arrive (#1479).
#[allow(clippy::too_many_arguments)]
pub async fn run_remote_rooted(
    destination: impl Into<Destination>,
    root: &Path,
    subdir: Option<&str>,
    command: Vec<String>,
    env: Vec<(String, String)>,
    limits: impl Into<TimeLimits>,
    pull_changes: bool,
    on_root: impl FnOnce(&str),
    on_output: impl FnMut(bool, &[u8]),
) -> Result<RemoteOutcome> {
    run_remote_rooted_inner(
        destination.into(),
        root,
        subdir,
        command,
        env,
        limits,
        pull_changes,
        on_root,
        on_output,
        false,
    )
    .await
}

/// MCP serializes command writers separately, but permits readers until writeback.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_remote_for_tool(
    remote: SocketAddr,
    root: &Path,
    subdir: Option<&str>,
    command: Vec<String>,
    env: Vec<(String, String)>,
    limits: impl Into<TimeLimits>,
    pull_changes: bool,
    on_output: impl FnMut(bool, &[u8]),
) -> Result<RemoteOutcome> {
    run_remote_rooted_inner(
        remote.into(),
        root,
        subdir,
        command,
        env,
        limits,
        pull_changes,
        |_| {},
        on_output,
        true,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_remote_rooted_inner(
    destination: Destination,
    root: &Path,
    subdir: Option<&str>,
    command: Vec<String>,
    env: Vec<(String, String)>,
    limits: impl Into<TimeLimits>,
    pull_changes: bool,
    on_root: impl FnOnce(&str),
    mut on_output: impl FnMut(bool, &[u8]),
    lock_writeback: bool,
) -> Result<RemoteOutcome> {
    anyhow::ensure!(!command.is_empty(), "empty command");
    let limits = limits.into();
    let identity: WorkspaceIdentity = workspace_identity(root);
    let mut writeback = Writeback::capture(root, pull_changes, rust_formatter(&command))?;
    let request = WireMessage::ExecRequest(ExecRequest {
        client_workspace_root: root.to_string_lossy().to_string(),
        base_workspace_name: Some(identity.name.clone()),
        command,
        env,
        timeout_secs: limits.total_secs,
        idle_timeout_secs: limits.idle_secs,
        pull_changes,
        subdir: subdir.map(str::to_string),
        client_agent: Some(prod_code_protocol::detect_client_agent()),
        client_host: Some(prod_code_protocol::client_host()),
    });
    let Started {
        remote,
        prepared,
        mut monitor,
        first,
    } = Box::pin(start(
        destination.node(),
        root,
        &identity,
        request,
        &mut on_output,
    ))
    .await?;
    let Prepared {
        mut framed,
        server_root,
        executor,
        sync_omitted,
        remote: _,
    } = prepared;
    on_root(&server_root);
    if !lock_writeback && let Some(warning) = crate::sync::sync_omission_warning(&sync_omitted) {
        on_output(true, format!("[prod-code exec] {warning}\n").as_bytes());
    }
    if let Some(warning) = crate::sync::stale_mirror_warning(&sync_omitted) {
        on_output(true, format!("[prod-code exec] {warning}\n").as_bytes());
    }
    let mut pending = Some(first);

    // Once writeback begins, keep readers out until the final result so multiple
    // change frames cannot expose a partially applied set of files.
    let mut writeback_guard = None;
    let mut idle = None;
    loop {
        let frame = match pending.take() {
            Some(frame) => frame,
            None => monitor.next(&mut framed, &mut on_output).await?,
        };
        match frame {
            Some(Ok(WireMessage::ExecChunk(chunk))) => {
                if let Some(data) = chunk.data.as_deref() {
                    on_output(chunk.stderr, data);
                }
            }
            Some(Ok(WireMessage::ExecChanges(changes))) => {
                if pull_changes {
                    if lock_writeback && writeback_guard.is_none() {
                        writeback_guard = Some(
                            crate::tools::execution::workspace_mutation_lock(root)
                                .write_owned()
                                .await,
                        );
                    }
                    writeback.apply(root, &remote.to_string(), changes.files)?;
                }
            }
            Some(Ok(WireMessage::ExecIdle(said))) => idle = Some(said),
            Some(Ok(WireMessage::ExecExit(exit))) => {
                let places = crate::cluster::PlacementStore::user();
                destination.remember(&places, root, subdir.unwrap_or("."), remote);
                let _ = framed
                    .send(WireMessage::Disconnect {
                        reason: "exec finished".to_string(),
                    })
                    .await;
                // Only the written-back list is classified; nothing else is walked.
                let upload_excluded =
                    crate::sync::classify_upload_exclusions(root, &writeback.pulled);
                return Ok(RemoteOutcome {
                    executor,
                    idle: IdleOutcome::of(limits, idle, exit.error.is_none()),
                    exit,
                    sync_omitted,
                    upload_excluded,
                    pulled_files: writeback.pulled,
                    relaid_files: writeback.relaid,
                    kept_files: writeback.kept,
                    platform_files: writeback.platform_files,
                });
            }
            Some(Ok(WireMessage::Pong)) | Some(Ok(WireMessage::LspPayload(_))) => {}
            Some(Ok(other)) => anyhow::bail!("unexpected message during exec: {other:?}"),
            // A reset from a keepalive probe lands here too: the node went away without a
            // close, and whether the command finished there cannot be known (#256).
            Some(Err(e)) => {
                if !writeback.pulled.is_empty() {
                    anyhow::bail!(
                        "lost the connection to the gateway after receiving and applying {} changed file(s) ({e}); the command's exit code is unknown",
                        writeback.pulled.len()
                    );
                } else {
                    anyhow::bail!(
                        "lost the connection to the gateway during exec ({e}); the command's result is unknown"
                    );
                }
            }
            None => {
                if !writeback.pulled.is_empty() {
                    anyhow::bail!(
                        "gateway closed the connection after sending {} changed file(s); the command's exit code is unknown",
                        writeback.pulled.len()
                    );
                } else {
                    anyhow::bail!(
                        "gateway closed the connection during exec; the command's result is unknown"
                    );
                }
            }
        }
    }
}

pub async fn run_polyglot_remote(
    remote: SocketAddr,
    root: &Path,
    req: RemoteExecRequest,
    mut on_stream: impl FnMut(RemoteExecStream),
) -> Result<PolyglotRemoteOutcome> {
    let identity: WorkspaceIdentity = workspace_identity(root);
    let pull_changes = req.pull_changes;
    // Structured check/test/lint actions are not evidence of a formatter-only command.
    let mut writeback = Writeback::capture(root, pull_changes, false)?;
    let mut progress = |stderr, data: &[u8]| {
        on_stream(RemoteExecStream::Chunk(prod_code_protocol::ExecChunk {
            stderr,
            data: Some(data.to_vec()),
        }))
    };
    let request = WireMessage::RemoteExecRequest(req);
    let Started {
        remote,
        prepared,
        mut monitor,
        first,
    } = Box::pin(start(remote, root, &identity, request, &mut progress)).await?;
    let Prepared {
        mut framed,
        executor,
        sync_omitted,
        ..
    } = prepared;
    if let Some(warning) = crate::sync::sync_omission_warning(&sync_omitted) {
        progress(true, format!("[prod-code exec] {warning}\n").as_bytes());
    }
    if let Some(warning) = crate::sync::stale_mirror_warning(&sync_omitted) {
        progress(true, format!("[prod-code exec] {warning}\n").as_bytes());
    }
    let mut pending = Some(first);

    loop {
        let mut progress = |stderr, data: &[u8]| {
            on_stream(RemoteExecStream::Chunk(prod_code_protocol::ExecChunk {
                stderr,
                data: Some(data.to_vec()),
            }))
        };
        let frame = match pending.take() {
            Some(frame) => frame,
            None => monitor.next(&mut framed, &mut progress).await?,
        };
        match frame {
            Some(Ok(WireMessage::RemoteExecStream(stream_ev))) => {
                on_stream(stream_ev);
            }
            Some(Ok(WireMessage::ExecChanges(changes))) => {
                if pull_changes {
                    writeback.apply(root, &remote.to_string(), changes.files)?;
                }
            }
            Some(Ok(WireMessage::RemoteExecResult(result))) => {
                let _ = framed
                    .send(WireMessage::Disconnect {
                        reason: "remote exec finished".to_string(),
                    })
                    .await;
                return Ok(PolyglotRemoteOutcome {
                    executor,
                    result,
                    pulled_files: writeback.pulled,
                    relaid_files: writeback.relaid,
                    kept_files: writeback.kept,
                    platform_files: writeback.platform_files,
                });
            }
            Some(Ok(WireMessage::Pong)) | Some(Ok(WireMessage::LspPayload(_))) => {}
            Some(Ok(other)) => anyhow::bail!("unexpected message during remote exec: {other:?}"),
            Some(Err(e)) => {
                if !writeback.pulled.is_empty() {
                    anyhow::bail!(
                        "lost the connection to the gateway after receiving and applying {} changed file(s) ({e}); the command's exit code is unknown",
                        writeback.pulled.len()
                    );
                } else {
                    anyhow::bail!(
                        "lost the connection to the gateway during remote exec ({e}); the command's result is unknown"
                    );
                }
            }
            None => {
                if !writeback.pulled.is_empty() {
                    anyhow::bail!(
                        "gateway closed the connection after sending {} changed file(s); the command's exit code is unknown",
                        writeback.pulled.len()
                    );
                } else {
                    anyhow::bail!(
                        "gateway closed the connection during remote exec; the command's result is unknown"
                    );
                }
            }
        }
    }
}
