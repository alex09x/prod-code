/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! One pull's connection to its node. A connection that ends during a file is opened again and
//! the file goes on from the bytes already received (#2401).

use crate::cluster::NodePolicy;
use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{
    AnyStream, PULL_CHUNK_BYTES, ProdCodeCodec, PullFileRequest, PullFileResponse, WireMessage,
};
use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;
use tokio_util::codec::Framed;

/// How often one file's transfer connects again. The pauses double from [`FIRST_PAUSE`] and add
/// up to about 32 s: a gateway that restarts first lets its running commands end.
const MAX_RECONNECTS: u32 = 7;
const FIRST_PAUSE: Duration = Duration::from_millis(250);
/// How long the node may take to answer one request.
const ANSWER_LIMIT: Duration = Duration::from_secs(60);

/// A file as the node has it.
pub(super) struct PulledFile {
    pub bytes: Vec<u8>,
    pub executable: bool,
}

/// What came back for one request.
enum Answer {
    Chunk(PullFileResponse),
    /// The connection ended before the answer, with what is known about why.
    Lost(String),
}

pub(super) struct Transfer<'a> {
    remote: SocketAddr,
    root: &'a Path,
    policy: &'a NodePolicy,
    base_name: String,
    framed: Framed<AnyStream, ProdCodeCodec>,
    first_pause: Duration,
    /// The checkout's copy on the node, from its first answer.
    pub copy: String,
}

impl<'a> Transfer<'a> {
    pub async fn open(
        remote: SocketAddr,
        root: &'a Path,
        policy: &'a NodePolicy,
        base_name: String,
    ) -> Result<Self> {
        let framed = connect(remote, root, policy).await?;
        Ok(Self {
            remote,
            root,
            policy,
            base_name,
            framed,
            first_pause: FIRST_PAUSE,
            copy: String::new(),
        })
    }

    /// Reads `name` whole. `refused` turns the node's own error (no such file) into the caller's.
    pub async fn file(
        &mut self,
        name: &str,
        refused: impl Fn(&str, &str) -> anyhow::Error,
    ) -> Result<PulledFile> {
        let remote = self.remote;
        let mut bytes = Vec::new();
        let mut total = None;
        let mut reconnects = 0;
        // Set by a new connection: the file may have been built again meanwhile.
        let mut resumed = false;
        loop {
            let offset = bytes.len() as u64;
            let response = match self.ask(name, offset).await? {
                Answer::Chunk(response) => response,
                Answer::Lost(_) if self.copy.is_empty() => anyhow::bail!(
                    "node {remote} closed the connection while pulling {name}; nothing was written. A gateway older than the client cannot pull artifacts: update it, or use the node printed by prod-code exec"
                ),
                Answer::Lost(reason) => {
                    self.reconnect(&mut reconnects, reason, name, offset, total)
                        .await?;
                    resumed = true;
                    continue;
                }
            };
            if self.copy.is_empty() {
                self.copy = response.server_workspace_root.clone();
            }
            anyhow::ensure!(
                response.server_workspace_root == self.copy && response.offset == offset,
                "artifact copy or offset changed during pull from node {remote}"
            );
            let changed = total.is_some_and(|expected| expected != response.total_bytes);
            if resumed && offset > 0 && (changed || response.file.error.is_some()) {
                // Another build of the file: what was received is no part of it.
                bytes.clear();
                total = None;
                resumed = false;
                continue;
            }
            resumed = false;
            if let Some(error) = response.file.error {
                return Err(refused(&self.copy, &error));
            }
            let chunk = response
                .file
                .content
                .context("artifact response had no content")?;
            anyhow::ensure!(
                chunk.len() as u64 <= PULL_CHUNK_BYTES,
                "oversized artifact chunk"
            );
            anyhow::ensure!(!changed, "artifact changed size during pull");
            total = Some(response.total_bytes);
            bytes.extend_from_slice(&chunk);
            anyhow::ensure!(
                bytes.len() as u64 <= response.total_bytes,
                "artifact exceeded reported size"
            );
            if !response.file.truncated {
                anyhow::ensure!(
                    bytes.len() as u64 == response.total_bytes,
                    "incomplete artifact pull"
                );
                return Ok(PulledFile {
                    bytes,
                    executable: response.file.is_executable.unwrap_or(false),
                });
            }
            anyhow::ensure!(!chunk.is_empty(), "artifact pull made no progress");
        }
    }

    pub async fn finish(mut self) {
        let _ = self
            .framed
            .send(WireMessage::Disconnect {
                reason: "pull finished".into(),
            })
            .await;
    }

    async fn ask(&mut self, name: &str, offset: u64) -> Result<Answer> {
        let (remote, copy) = (self.remote, &self.copy);
        let request = WireMessage::PullFileRequest(PullFileRequest {
            client_workspace_root: self.root.to_string_lossy().into_owned(),
            base_workspace_name: Some(self.base_name.clone()),
            path: name.to_string(),
            offset,
            list_directory: false,
        });
        if let Err(error) = self.framed.send(request).await {
            return Ok(Answer::Lost(error.to_string()));
        }
        let deadline = tokio::time::Instant::now() + ANSWER_LIMIT;
        loop {
            let next = tokio::time::timeout_at(deadline, self.framed.next())
                .await
                .with_context(|| format!("pull {name} timed out on node {remote}, copy {copy}"))?;
            match next {
                Some(Ok(WireMessage::PullFileResponse(response))) => {
                    return Ok(Answer::Chunk(response));
                }
                Some(Ok(WireMessage::Pong | WireMessage::LspPayload(_) | WireMessage::Auth(_))) => {
                }
                Some(Ok(WireMessage::Disconnect { reason })) => return Ok(Answer::Lost(reason)),
                Some(Err(error)) if !copy.is_empty() => {
                    return Ok(Answer::Lost(error.to_string()));
                }
                None => return Ok(Answer::Lost("the node closed it".to_string())),
                _ => anyhow::bail!(
                    "artifact pull unavailable on node {remote}; update the gateway to support PullFileRequest and use the node printed by prod-code exec"
                ),
            }
        }
    }

    /// Opens a new connection to the same node, or says how far the file got.
    async fn reconnect(
        &mut self,
        reconnects: &mut u32,
        mut reason: String,
        name: &str,
        offset: u64,
        total: Option<u64>,
    ) -> Result<()> {
        let remote = self.remote;
        while *reconnects < MAX_RECONNECTS {
            tokio::time::sleep(self.first_pause * 2u32.pow(*reconnects)).await;
            *reconnects += 1;
            match connect(remote, self.root, self.policy).await {
                Ok(framed) => {
                    tracing::info!(%remote, name, offset, reason, "pull goes on over a new connection");
                    self.framed = framed;
                    return Ok(());
                }
                Err(error) => reason = format!("{error:#}"),
            }
        }
        let of = total
            .map(|total| format!(" of {total}"))
            .unwrap_or_default();
        anyhow::bail!(
            "lost the connection to node {remote} while pulling {name}, after {offset}{of} bytes, and connecting again {MAX_RECONNECTS} times did not finish it ({reason}); nothing was written. Pull again once the node answers `prod-code status`"
        )
    }
}

/// Artifacts come only from a node the checkout's pin allows, confirmed under a strict pin before
/// anything is asked of it (#1793), on every connection.
async fn connect(
    remote: SocketAddr,
    root: &Path,
    policy: &NodePolicy,
) -> Result<Framed<AnyStream, ProdCodeCodec>> {
    let stream = prod_code_protocol::transport::connect(remote).await
        .with_context(|| format!("cannot pull from node {remote}; use the node printed by prod-code exec (--remote NODE)"))?;
    let mut framed = Framed::new(stream, ProdCodeCodec::new());
    crate::cluster::confirm_gate(&mut framed, remote, root, policy).await?;
    Ok(framed)
}

#[cfg(test)]
#[path = "artifact_transfer_tests.rs"]
mod tests;
