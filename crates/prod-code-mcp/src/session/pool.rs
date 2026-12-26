/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use anyhow::Result;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use crate::sync::{engine_project, workspace_identity};

use super::lifecycle::{PoolKey, QueryLease};
pub(crate) use super::lifecycle::{pool, session_slot};
use super::types::{LspSession, Moved, OPEN_BUDGET, budget_for, timeout_error};

pub(crate) fn is_connection_error(err: &anyhow::Error) -> bool {
    let text = format!("{err:#}").to_ascii_lowercase();
    text.contains("closed")
        || text.contains("disconnected")
        || text.contains("timeout")
        || text.contains("timed out")
        || text.contains("broken pipe")
        || text.contains("reset")
        || text.contains("decode")
        || text.contains("connection")
        || text.contains("rebalanced to")
        // The gateway's language server crashed: a new session gets a new one (#355).
        || text.contains("has exited")
}

/// The checkout a query about `file` is asked in, and the key of its pooled session: one per
/// node, checkout and nested project.
pub(crate) fn pool_key(remote: SocketAddr, root: &Path, file: &Path) -> (PathBuf, PoolKey) {
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    // A local file of another checkout, such as a clone next to this one, is asked about in
    // that checkout's own session: this one's analyzer never loaded it, and a server of another
    // language only fails on it (#353).
    let root = crate::sync::other_checkout(&root, file).unwrap_or(root);
    let (subpath, mut engine) = engine_project(&root, file);
    if let Some(own) = crate::sync::engine_for_file(file)
        && engine == crate::sync::expected_engine(&root)
        && Some(own) != engine
    {
        engine = Some(own);
    }
    let key = PoolKey {
        remote,
        identity: crate::watch::root_identity(&root),
        root: root.clone(),
        subpath: subpath.unwrap_or_default(),
        engine: engine.unwrap_or_default().to_string(),
    };
    (root, key)
}

/// `file` and `params` with the file's real path when only that path is inside `root`, the
/// checkout's real root: every URI of the alias in `params` becomes the real one. A path already
/// under `root`, or one only the node has, is left as it is.
fn real_request(
    root: &Path,
    file: &Path,
    mut params: serde_json::Value,
) -> (PathBuf, serde_json::Value) {
    let Some(real) = std::fs::canonicalize(file)
        .ok()
        .filter(|real| !file.starts_with(root) && real.starts_with(root) && real != file)
    else {
        return (file.to_path_buf(), params);
    };
    if let (Ok(alias), Ok(actual)) = (
        url::Url::from_file_path(file),
        url::Url::from_file_path(&real),
    ) {
        replace_string(&mut params, alias.as_str(), actual.as_str());
    }
    (real, params)
}

fn replace_string(value: &mut serde_json::Value, from: &str, to: &str) {
    match value {
        serde_json::Value::String(s) if s == from => *s = to.to_string(),
        serde_json::Value::Array(items) => {
            for item in items {
                replace_string(item, from, to);
            }
        }
        serde_json::Value::Object(map) => {
            for item in map.values_mut() {
                replace_string(item, from, to);
            }
        }
        _ => {}
    }
}

/// [`LspSession::engine_age`] of the pooled session that answers about `file` in the checkout
/// at `root`; `None` when there is none yet or its gateway does not say (#381).
pub async fn pooled_engine_age(
    remote: SocketAddr,
    root: &Path,
    file: &Path,
) -> Option<std::time::Duration> {
    let (_, key) = pool_key(remote, root, file);
    let slot = pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned()?;
    // Metadata is advisory; it must not queue behind a query just to report its age.
    let session = slot.try_lock().ok()?;
    session.as_ref().and_then(LspSession::engine_age)
}

/// [`LspSession::index_age`] of the pooled session that answers about `file` in the checkout at
/// `root`: how long its server has had to index since its engine loaded or its last refresh
/// with changed files; `None` when there is none yet or its gateway does not say (#1422).
pub async fn pooled_index_age(
    remote: SocketAddr,
    root: &Path,
    file: &Path,
) -> Option<std::time::Duration> {
    let (_, key) = pool_key(remote, root, file);
    let slot = pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned()?;
    // Metadata is advisory; it must not queue behind a query just to report its age.
    let session = slot.try_lock().ok()?;
    session.as_ref().and_then(LspSession::index_age)
}

/// [`LspSession::index_gated`] of the pooled session that answers about `file` in the checkout
/// at `root`; `false` when there is none yet (#391).
pub async fn pooled_index_gated(remote: SocketAddr, root: &Path, file: &Path) -> bool {
    let (_, key) = pool_key(remote, root, file);
    let Some(slot) = pool()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned()
    else {
        return false;
    };
    slot.try_lock()
        .ok()
        .and_then(|session| session.as_ref().map(LspSession::index_gated))
        .unwrap_or(false)
}

/// Whether `node` answers and, for a file of a language, has a server for it.
async fn serves(node: SocketAddr, engine: Option<&str>) -> bool {
    match engine {
        Some(engine) => crate::cluster::default_serves(node, engine).await,
        None => crate::cluster::is_alive(node).await,
    }
}

/// Runs one query on the pooled session for `root` (opening it on first use): local
/// changes are pushed first when the watcher saw any, and a session whose connection died
/// (gateway restart) is replaced and the query retried once.
pub async fn pooled_query(
    remote: SocketAddr,
    root: &Path,
    file: &Path,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value> {
    pooled_query_in(
        &crate::cluster::PlacementStore::user(),
        remote,
        root,
        file,
        method,
        params,
    )
    .await
}

/// [`pooled_query`] reading and forgetting the node a checkout last used in `placement`, which a
/// test makes over a file of its own: the user's file is shared by every process that runs, and
/// one test's entry was overwritten by another's (#1986).
pub(crate) async fn pooled_query_in(
    placement: &crate::cluster::PlacementStore,
    remote: SocketAddr,
    root: &Path,
    file: &Path,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value> {
    pooled_query_with_budget_in(
        placement,
        remote,
        root,
        file,
        method,
        params,
        budget_for(method).max(OPEN_BUDGET),
    )
    .await
}

#[cfg(test)]
pub(crate) async fn pooled_query_with_budget(
    remote: SocketAddr,
    root: &Path,
    file: &Path,
    method: &str,
    params: serde_json::Value,
    budget: std::time::Duration,
) -> Result<serde_json::Value> {
    pooled_query_with_budget_in(
        &crate::cluster::PlacementStore::user(),
        remote,
        root,
        file,
        method,
        params,
        budget,
    )
    .await
}

pub(crate) async fn pooled_query_with_budget_in(
    placement: &crate::cluster::PlacementStore,
    remote: SocketAddr,
    root: &Path,
    file: &Path,
    method: &str,
    params: serde_json::Value,
    budget: std::time::Duration,
) -> Result<serde_json::Value> {
    let deadline = tokio::time::Instant::now() + budget;
    let (root, key) = pool_key(remote, root, file);
    // A file reached through a symlink alias of the checkout is asked about by its real path,
    // in the request too: the node translates paths under `root`, never under the alias (#1423).
    let (file, params) = real_request(&root, file, params);
    let file = file.as_path();
    let slot = QueryLease::new(session_slot(&key).await);
    // A caller whose own budget ends during this wait reports a queued call, not a busy
    // analyzer: nothing of this query has reached the gateway yet (#1814).
    crate::sync::types::set_active_sync_stage(Some(crate::sync::types::QUEUED_FOR_SESSION));
    let stored = tokio::time::timeout_at(deadline, slot.lock()).await;
    crate::sync::types::set_active_sync_stage(None);
    let mut stored =
        stored.map_err(|_| timeout_error(crate::sync::types::QUEUED_FOR_SESSION, budget))?;
    // The slot stays empty while the request owns the connection. Cancellation drops the
    // connection too, rather than caching an interrupted sync or an unread reply (#430).
    let mut session = stored.take();
    let result = tokio::time::timeout_at(deadline, async {
        // Where the gateway sent the question in the first attempt.
        let mut moved: Option<SocketAddr> = None;
        for attempt in 0..2 {
            // The node a valid remembered placement names, when there is one.
            let mut placed: Option<SocketAddr> = None;
            let ws_identity = workspace_identity(&root);
            let (_, mut file_engine) = engine_project(&root, file);
            if let Some(own) = crate::sync::engine_for_file(file)
                && file_engine == crate::sync::expected_engine(&root)
                && Some(own) != file_engine
            {
                file_engine = Some(own);
            }
            let root_engine = crate::sync::expected_engine(&root);
            let belongs_to_root_engine =
                root_engine.is_none() || file_engine.is_none() || file_engine == root_engine;
            let ws_name = ws_identity.base.as_deref().unwrap_or(&ws_identity.name);
            let engine_key = file_engine.map(|eng| format!("{ws_name}#{eng}"));
            let policy = crate::cluster::policy_for_root(&root)?;
            if let Some(ref key) = engine_key
                && let Some(remembered) = placement.remembered(key)
                && policy.allows(remembered)
            {
                if serves(remembered, file_engine).await {
                    placed = Some(remembered);
                } else {
                    placement.forget(key);
                }
            } else if belongs_to_root_engine
                && let Some(remembered) = placement.remembered(ws_name)
                && policy.allows(remembered)
                && serves(remembered, file_engine).await
            {
                placed = Some(remembered);
            }
            // Without a remembered placement, a session already on an address the policy allows
            // stays put, even when that address is not the first one the pin names (#2266); the
            // pinned node is chosen from the request's remote only when there is no session.
            let wanted = match (moved.or(placed), session.as_ref()) {
                (Some(placed), _) => placed,
                (None, Some(current)) if policy.allows(current.remote) => current.remote,
                (None, _) => crate::cluster::place_within(&policy, remote)?,
            };
            if let Some(ref current) = session {
                if current.remote != wanted {
                    tracing::info!(
                        from = %current.remote,
                        to = %wanted,
                        "retiring established session because placement was rebalanced"
                    );
                    let old_session = session.take().expect("session present");
                    tokio::spawn(async move {
                        old_session.close().await;
                    });
                }
            }
            if session.is_none() {
                let generation = crate::watch::current_generation(&root);
                let mut opened = LspSession::open(wanted, &root, Some(file)).await?;
                opened.follows_moves = true;
                session = Some(opened);
                crate::watch::mark_synced(&root, generation);
                slot.generation.store(generation, Ordering::Relaxed);
            }
            let current = session.as_mut().expect("just inserted");
            let generation = crate::watch::current_generation(&root);
            let result = async {
                if slot.generation.load(Ordering::Relaxed) != generation
                    || crate::watch::sync_due(&root, generation)
                {
                    current.refresh().await?;
                    crate::watch::mark_synced(&root, generation);
                    slot.generation.store(generation, Ordering::Relaxed);
                    crate::call_tree::clear_call_hierarchy_cache_for(&root);
                }
                current.query(file, method, params.clone()).await
            }
            .await;
            match result {
                Ok(value) => return Ok(value),
                Err(err) if is_connection_error(&err) => {
                    session = None;
                    // Not every address of the cluster can be reached from here.
                    if let Some(to) = err.downcast_ref::<Moved>().and_then(|moved| moved.to)
                        && policy.allows(to)
                        && serves(to, file_engine).await
                    {
                        placement.remember_move(&root, file_engine, to);
                        moved = Some(to);
                    }
                    // A timeout is already a spent budget; repeating the same analysis
                    // immediately used to double the wait. The next call may retry it.
                    let lower = format!("{err:#}").to_ascii_lowercase();
                    let timeout = lower.contains("timeout") || lower.contains("timed out");
                    if attempt == 0 && !timeout && method != "workspace/executeCommand" {
                        continue;
                    }
                    return Err(err);
                }
                Err(err) => return Err(err),
            }
        }
        unreachable!("two attempts always return")
    })
    .await;
    match result {
        Ok(result) => {
            *stored = session;
            result
        }
        Err(_) => Err(timeout_error(
            &format!("running {method} (including sync and engine load)"),
            budget,
        )),
    }
}
