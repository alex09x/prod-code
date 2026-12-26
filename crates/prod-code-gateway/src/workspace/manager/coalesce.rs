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
use std::path::Path;
use std::sync::Arc;
use tokio::sync::broadcast;

use super::super::loader::{LoadState, lead};
use super::super::paths::split_worktree_base;
use super::super::session::WorkspaceLease;
use super::super::types::WorkspaceKey;
use super::types::WorkspaceManager;

#[cfg(test)]
mod tests;

impl WorkspaceManager {
    /// Retrieve or load a shared workspace using leader-follower coalescing, and note that it
    /// is in use, so that a restart can load it again (#1976).
    pub async fn get_or_load(
        self: &Arc<Self>,
        workspace_root: &Path,
        engine: &str,
    ) -> Result<WorkspaceLease> {
        let lease = self.get_or_load_untracked(workspace_root, engine).await?;
        if let Some(recent) = self.recent.get() {
            recent.touch(workspace_root, engine);
        }
        Ok(lease)
    }

    /// Loads `engine` for `workspace_root` ahead of any request, and only if nothing is there.
    /// A workspace is kept once per root, whatever its engine, and a load of another engine
    /// replaces the one that is there, so a load nobody asked for must not: a root that is
    /// loading or still alive is left alone. Worktrees load on demand (#1976). Without memory for
    /// another engine it is refused, and unloads none that was used before it.
    pub(crate) async fn load_ahead(
        self: &Arc<Self>,
        workspace_root: &Path,
        engine: &str,
    ) -> Result<crate::warmup::Ahead> {
        use crate::warmup::Ahead;
        if split_worktree_base(workspace_root).is_some_and(|base| base != workspace_root) {
            return Ok(Ahead::Worktree);
        }
        let key = WorkspaceKey(workspace_root.to_path_buf());
        let is_there = |state: Option<&LoadState>| match state {
            Some(LoadState::Loading(_)) => true,
            Some(LoadState::Ready(ws)) => !ws.has_dead_server(),
            None => false,
        };
        if is_there(self.workspaces.read().await.get(&key)) {
            return Ok(Ahead::Present);
        }
        if let Err(shortfall) = self.admission.try_reserve(engine) {
            let reclaimed = 0;
            return Err(crate::admission::CapacityRefused {
                shortfall,
                reclaimed,
            }
            .into());
        }
        let (tx, replaced) = {
            let mut guard = self.workspaces.write().await;
            if is_there(guard.get(&key)) {
                return Ok(Ahead::Present);
            }
            // Nothing there, or a workspace whose server has exited: take the slot, as a load
            // asked for by a request does.
            let mut replaced = Vec::new();
            if let Some(LoadState::Ready(ws)) = guard.remove(&key) {
                replaced.push(ws);
            }
            let (tx, _rx) = broadcast::channel(1);
            guard.insert(key.clone(), LoadState::Loading(tx.clone()));
            (tx, replaced)
        };
        let (leader_tx, leader_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(lead(
            Arc::clone(self),
            key,
            engine.to_string(),
            tx,
            replaced,
            leader_tx,
        ));
        match leader_rx.await {
            Ok(result) => result.map(|_lease| Ahead::Loaded),
            Err(_) => anyhow::bail!("the workspace load ended without a result"),
        }
    }

    /// [`Self::get_or_load`] without noting a use.
    pub(crate) async fn get_or_load_untracked(
        self: &Arc<Self>,
        workspace_root: &Path,
        engine: &str,
    ) -> Result<WorkspaceLease> {
        // Each root gets its own ridx process and index, including linked worktrees.
        self.get_or_load_direct(workspace_root, engine).await
    }

    pub(crate) async fn get_or_load_direct(
        self: &Arc<Self>,
        workspace_root: &Path,
        engine: &str,
    ) -> Result<WorkspaceLease> {
        let key = WorkspaceKey(workspace_root.to_path_buf());

        loop {
            let waiting = {
                let guard = self.workspaces.read().await;
                match guard.get(&key) {
                    Some(LoadState::Ready(ws)) if ws.reusable_for(engine) => {
                        return Ok(WorkspaceLease::acquire(Arc::clone(ws)));
                    }
                    Some(LoadState::Ready(ws)) => {
                        tracing::info!(workspace = ?workspace_root, previous = %ws.engine, engine,
                            server_exited = ws.has_dead_server(),
                            "Workspace engine changed or its server exited; reloading");
                        None
                    }
                    Some(LoadState::Loading(tx)) => Some(tx.subscribe()),
                    None => None,
                }
            };
            if let Some(mut waiting) = waiting {
                match waiting.recv().await {
                    Ok(Ok(_)) => continue,
                    Ok(Err(err)) => anyhow::bail!("Workspace load failed: {err}"),
                    Err(err) => anyhow::bail!("Leader dropped load broadcast: {err}"),
                }
            }

            let (tx, _rx) = broadcast::channel(1);
            let mut replaced = Vec::new();
            let waiting = {
                let mut guard = self.workspaces.write().await;
                let stale = matches!(guard.get(&key), Some(LoadState::Ready(ws)) if !ws.reusable_for(engine));
                if stale && let Some(LoadState::Ready(ws)) = guard.remove(&key) {
                    replaced.push(ws);
                }
                match guard.get(&key) {
                    Some(LoadState::Ready(ws)) => {
                        return Ok(WorkspaceLease::acquire(Arc::clone(ws)));
                    }
                    Some(LoadState::Loading(existing)) => Some(existing.subscribe()),
                    None => {
                        guard.insert(key.clone(), LoadState::Loading(tx.clone()));
                        None
                    }
                }
            };
            if let Some(mut waiting) = waiting {
                match waiting.recv().await {
                    Ok(Ok(_)) => continue,
                    Ok(Err(err)) => anyhow::bail!("Workspace load failed: {err}"),
                    Err(err) => anyhow::bail!("Leader dropped load broadcast: {err}"),
                }
            }

            let (leader_tx, leader_rx) = tokio::sync::oneshot::channel();
            tokio::spawn(lead(
                Arc::clone(self),
                key.clone(),
                engine.to_string(),
                tx,
                replaced,
                leader_tx,
            ));
            return match leader_rx.await {
                Ok(result) => result,
                Err(_) => anyhow::bail!("the workspace load ended without a result"),
            };
        }
    }
}
