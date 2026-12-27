/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use anyhow::{Context, Result};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use tokio::sync::Mutex;

use super::probes::wait_for_swift_build_settings;
use super::shared::SharedWorkspace;
use super::types::unix_now;

impl SharedWorkspace {
    /// Proposals need a private process so they never replace the saved view.
    pub async fn validation_view(
        self: &Arc<Self>,
        admission: &Arc<crate::admission::Admission>,
    ) -> Result<Arc<SharedWorkspace>> {
        if self.generic_engine.is_some() {
            return self.generic_validation_view(admission).await;
        }
        Ok(Arc::clone(self))
    }

    /// The validation view of a generic-language workspace: this workspace, answered by a
    /// second language server that nothing but validation touches (#293, #466).
    ///
    /// clangd keeps a closed document in its index as it was last built, and builds a source
    /// against the preamble it already has before it notices that a header changed back. So a
    /// validation session's proposed texts went on answering `references` and diagnostics in
    /// the server every other session asks, after the session had closed them. On a second
    /// server they stay there. It indexes nothing in the background, costs one more clangd
    /// while the workspace is loaded, and is dropped with it. If it cannot start, validation
    /// fails clearly rather than putting proposal overlays into the main server.
    pub(crate) async fn generic_validation_view(
        self: &Arc<Self>,
        admission: &Arc<crate::admission::Admission>,
    ) -> Result<Arc<SharedWorkspace>> {
        // Started in a task of its own: a session that stops
        // waiting leaves the start, and its reservation, to finish for the next one.
        let this = Arc::clone(self);
        let admission = Arc::clone(admission);
        let load_semaphore = Arc::clone(&this.engine_load_semaphore);
        let starting = tokio::spawn(async move {
            let root = this.root.clone();
            let engine = this.engine.clone();
            let config = if engine == "cpp" {
                prod_code_engine_generic::GenericLspConfig::for_cpp_validation()
            } else {
                this.generic_engine
                    .as_ref()
                    .expect("generic engine")
                    .config
                    .clone()
            };
            let mut slot = this.generic_validation.lock().await;
            if let Some(current) = slot.as_ref()
                && current.is_alive()
                && current.accepts_documents()
            {
                return Ok(Arc::clone(current));
            }
            if slot.take().is_some() {
                this.generic_validation_loaded
                    .store(false, Ordering::Relaxed);
            }
            let reservation = admission.try_reserve(&engine).map_err(|shortfall| {
                crate::admission::CapacityRefused {
                    shortfall,
                    reclaimed: 0,
                }
            })?;
            let _load_permit = load_semaphore
                .acquire_owned()
                .await
                .context("engine load semaphore closed")?;
            let started = prod_code_engine_generic::GenericLspEngine::spawn(&root, config).await;
            let started =
                Arc::new(started.with_context(|| {
                    format!("private {engine} validation server failed to start")
                })?);
            this.validation_settles(reservation);
            if engine == "swift" {
                wait_for_swift_build_settings(&started, &root).await;
            }
            tracing::info!(workspace = ?root, "generic validation server started");
            *slot = Some(Arc::clone(&started));
            this.generic_validation_loaded
                .store(true, Ordering::Relaxed);
            Ok::<_, anyhow::Error>(started)
        });
        let engine = starting
            .await
            .context("private generic validation server start task ended")??;
        Ok(Arc::new(SharedWorkspace {
            loaded_at: self.loaded_at,
            key: self.key.clone(),
            root: self.root.clone(),
            engine: self.engine.clone(),
            active_sessions: AtomicUsize::new(0),
            last_used: AtomicU64::new(unix_now()),
            private_servers: Default::default(),
            go_engine: None,
            generic_engine: Some(engine),
            backend: None,
            generic_validation: Mutex::new(None),
            generic_validation_loaded: AtomicBool::new(false),
            settling: Default::default(),
            generic_validation_session: Arc::clone(&self.generic_validation_session),
            engine_load_semaphore: Arc::clone(&self.engine_load_semaphore),
            base_workspace: None,
            attached_worktrees: AtomicUsize::new(0),
            detached: AtomicBool::new(false),
            unloaded: AtomicBool::new(false),
            rebalance_tx: self.rebalance_tx.clone(),
            manifest_mtimes: self.manifest_mtimes.clone(),
            server_files: self.server_files.clone(),
            build_scripts_allowed: self.build_scripts_allowed,
        }))
    }
}
