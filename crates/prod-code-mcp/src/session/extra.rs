/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Extra sessions for a TypeScript checkout. The checkout's pooled session answers one query at
//! a time, so the parallel tool calls of one client finished one after another. A read-only
//! navigation query that finds the pooled session in use runs on a session of its own to the
//! same gateway instead, as the same call from a second process does. The extra session syncs
//! the workspace for itself, never touches the pooled session's sync state, and is closed as
//! soon as its query is answered.

use anyhow::Result;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use super::lifecycle::PoolKey;
use super::placement::target_remote;
use super::pool::is_connection_error;
use super::types::{LspSession, timeout_error};

/// The sessions one TypeScript checkout may have at once: its pooled session and the extra ones.
/// A query that finds all of them in use waits for the pooled session, as it always did.
pub const MAX_SESSIONS_PER_CHECKOUT: usize = 4;

/// Whether `method` only reads: it changes no file, so any session of the checkout may answer it.
fn reads_only(method: &str) -> bool {
    matches!(
        method,
        "workspace/symbol"
            | "textDocument/definition"
            | "textDocument/declaration"
            | "textDocument/typeDefinition"
            | "textDocument/implementation"
            | "textDocument/references"
            | "textDocument/hover"
            | "textDocument/documentSymbol"
    )
}

fn in_use() -> &'static Mutex<HashMap<PoolKey, usize>> {
    static IN_USE: OnceLock<Mutex<HashMap<PoolKey, usize>>> = OnceLock::new();
    IN_USE.get_or_init(Default::default)
}

/// The right to hold one extra session of a checkout; it is given back on drop.
pub(super) struct ExtraSession(PoolKey);

impl ExtraSession {
    /// The right to a session besides the pooled one, when `method` is a read-only navigation
    /// query of a TypeScript checkout and fewer than [`MAX_SESSIONS_PER_CHECKOUT`] are in use.
    pub(super) fn reserve(key: &PoolKey, method: &str) -> Option<Self> {
        if key.engine != "typescript" || !reads_only(method) {
            return None;
        }
        let mut held = in_use().lock().unwrap_or_else(|e| e.into_inner());
        let count = held.entry(key.clone()).or_insert(0);
        if *count + 1 >= MAX_SESSIONS_PER_CHECKOUT {
            return None;
        }
        *count += 1;
        Some(Self(key.clone()))
    }
}

impl Drop for ExtraSession {
    fn drop(&mut self) {
        let mut held = in_use().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = held.get_mut(&self.0) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                held.remove(&self.0);
            }
        }
    }
}

/// What one query asks of an extra session.
pub(super) struct Call<'a> {
    pub placement: &'a crate::cluster::PlacementStore,
    pub remote: SocketAddr,
    pub root: &'a Path,
    pub file: &'a Path,
    pub method: &'a str,
    pub params: serde_json::Value,
    /// When the whole call ends, and the budget it was given (for the error that says so).
    pub deadline: tokio::time::Instant,
    pub budget: std::time::Duration,
}

impl ExtraSession {
    /// Runs one read-only query on a session opened for it, which syncs the workspace for itself
    /// and is closed when the query is answered. A dead connection is retried once on a new
    /// session, as the pooled session does.
    pub(super) async fn query(self, call: Call<'_>) -> Result<serde_json::Value> {
        let Call {
            placement,
            remote,
            root,
            file,
            method,
            params,
            deadline,
            budget,
        } = call;
        let run = async {
            for attempt in 0..2 {
                let target = target_remote(placement, remote, root, file).await?;
                let mut session = LspSession::open(target, root, Some(file)).await?;
                match session.query(file, method, params.clone()).await {
                    Ok(value) => {
                        tokio::spawn(session.close());
                        return Ok(value);
                    }
                    Err(err) if is_connection_error(&err) => {
                        let lower = format!("{err:#}").to_ascii_lowercase();
                        let timeout = lower.contains("timeout") || lower.contains("timed out");
                        if attempt == 0 && !timeout {
                            continue;
                        }
                        return Err(err);
                    }
                    Err(err) => {
                        tokio::spawn(session.close());
                        return Err(err);
                    }
                }
            }
            unreachable!("two attempts always return")
        };
        match tokio::time::timeout_at(deadline, run).await {
            Ok(result) => result,
            Err(_) => Err(timeout_error(
                &format!("running {method} (including sync and engine load)"),
                budget,
            )),
        }
    }
}
