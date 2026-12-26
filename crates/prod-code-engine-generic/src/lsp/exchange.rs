/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! One request to the language server and its answer.

use anyhow::{Context, Result};
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::sync::oneshot;

use crate::engine::GenericLspEngine;
use crate::types::{PendingRequest, lock_unpoisoned};

impl GenericLspEngine {
    /// Sends a request and waits for its answer, `timeout` at most. Whether the server's index is
    /// ready for the question is for the caller to know.
    pub(crate) async fn exchange(
        &self,
        method: &str,
        params: &Value,
        timeout: Duration,
    ) -> Result<Value> {
        let deadline = tokio::time::Instant::now() + timeout;
        let req_id = self.next_req_id.fetch_add(1, Ordering::Relaxed);
        let payload = serde_json::json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "method": method,
            "params": params
        });

        let body = payload.to_string();
        let frame = format!("Content-Length: {}\r\n\r\n{}", body.len(), body);
        let mut writer = tokio::time::timeout_at(deadline, self.stdin.lock())
            .await
            .with_context(|| format!("Timeout waiting to send LSP request '{method}'"))?;
        if !self.is_alive.load(Ordering::Acquire) {
            let details = self
                .exit_details()
                .await
                .map(|d| format!(": {d}"))
                .unwrap_or_default();
            anyhow::bail!("Language server process has exited before request '{method}'{details}");
        }
        let (tx, rx) = oneshot::channel();
        lock_unpoisoned(&self.pending_requests).insert(req_id, tx);
        // Declared after `writer`: cancellation or a write error retires the partial stream
        // while this request still owns the writer lock, before a queued writer can wake.
        let mut pending = PendingRequest {
            id: req_id,
            pending: Arc::clone(&self.pending_requests),
            child: Arc::clone(&self._child),
            is_alive: Arc::clone(&self.is_alive),
            frame_written: false,
        };
        tokio::time::timeout_at(deadline, writer.write_all(frame.as_bytes()))
            .await
            .with_context(|| format!("Timeout writing LSP request '{method}'"))?
            .with_context(|| format!("Failed to write LSP request '{method}'"))?;
        tokio::time::timeout_at(deadline, writer.flush())
            .await
            .with_context(|| format!("Timeout flushing LSP request '{method}'"))?
            .with_context(|| format!("Failed to flush LSP request '{method}'"))?;
        pending.frame_written = true;
        drop(writer);

        match tokio::time::timeout_at(deadline, rx).await {
            // A delivered response remains valid even if the reader has since observed EOF.
            Ok(Ok(answer)) => Ok(answer),
            Ok(Err(_)) => {
                let details = self
                    .exit_details()
                    .await
                    .map(|d| format!(": {d}"))
                    .unwrap_or_default();
                anyhow::bail!(
                    "Language server process has exited while answering '{method}'{details}"
                )
            }
            Err(_) => {
                anyhow::bail!("Timeout waiting for response to '{method}'");
            }
        }
    }
}
