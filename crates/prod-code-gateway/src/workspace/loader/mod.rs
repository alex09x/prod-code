/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

pub(crate) mod backend;
pub(crate) mod generic;
pub(crate) mod go;
pub(crate) mod ridx_unavailable;
#[cfg(test)]
mod ridx_unavailable_tests;
pub(crate) mod rust;

use anyhow::Result;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::broadcast;

use super::manager::WorkspaceManager;
use super::session::WorkspaceLease;
use super::shared::SharedWorkspace;
use super::types::WorkspaceKey;

/// State of an in-flight workspace load.
pub(crate) enum LoadState {
    Loading(broadcast::Sender<Result<Arc<SharedWorkspace>, String>>),
    Ready(Arc<SharedWorkspace>),
}

/// Drops unloaded workspaces on a blocking thread, after the map's lock is released: freeing an
/// analysis database takes a while, and must hold up neither other sessions nor a runtime
/// worker. Engines a session still holds live on until it ends.
pub(crate) async fn release(workspaces: Vec<Arc<SharedWorkspace>>) {
    if workspaces.is_empty() {
        return;
    }
    for ws in &workspaces {
        ws.mark_unloaded();
        if ws.active_sessions.load(Ordering::SeqCst) == 0 {
            ws.detach_overlay().await;
        }
    }
    let _ = tokio::task::spawn_blocking(move || {
        let count = workspaces.len();
        drop(workspaces);
        // What the engines freed goes back to the system, or it stays counted as in use and
        // admission refuses the next engine for it (#1590).
        let (before, after) = crate::memory::return_freed_memory();
        if let (Some(before), Some(after)) = (before, after) {
            let mb = |bytes: u64| bytes / (1024 * 1024);
            tracing::info!(
                unloaded = count,
                rss_before_mb = mb(before),
                rss_after_mb = mb(after),
                "🧹 [MEMORY] freed heap returned to the system after unloading"
            );
        }
    })
    .await;
}

/// Leads the load of `key` to its end: makes it Ready, or takes its Loading entry out of
/// the map when it failed or was refused, then answers the leader, if it still waits, and
/// the followers. Everything that could panic, dropping the replaced engines among it, runs
/// in a task of its own, so that a load that panics is answered too and never leaves its
/// Loading entry behind.
pub(crate) async fn lead(
    manager: Arc<WorkspaceManager>,
    key: WorkspaceKey,
    engine: String,
    tx: broadcast::Sender<Result<Arc<SharedWorkspace>, String>>,
    replaced: Vec<Arc<SharedWorkspace>>,
    leader: tokio::sync::oneshot::Sender<Result<WorkspaceLease>>,
) {
    let mgr = Arc::clone(&manager);
    let root = key.0.clone();
    let eng = engine.clone();
    let loading = tokio::spawn(async move {
        release(replaced).await;
        load_as_leader(&mgr, &root, &eng).await
    });
    let loaded = loading
        .await
        .unwrap_or_else(|err| Err(anyhow::anyhow!("the workspace load panicked: {err}")));
    match loaded {
        Ok((ws, reservation)) => {
            reservation.release_after_settling();
            let mut guard = manager.workspaces.write().await;
            let can_install = match guard.get(&key) {
                Some(LoadState::Loading(t)) => t.same_channel(&tx),
                None => true,
                _ => false,
            };
            if can_install {
                guard.insert(key, LoadState::Ready(Arc::clone(&ws)));
            }
            drop(guard);
            let session = (!leader.is_closed()).then(|| WorkspaceLease::acquire(Arc::clone(&ws)));
            if let Some(session) = session {
                let _ = leader.send(Ok(session));
            }
            let _ = tx.send(Ok(ws));
        }
        Err(err) => {
            {
                let mut guard = manager.workspaces.write().await;
                if matches!(guard.get(&key), Some(LoadState::Loading(t)) if t.same_channel(&tx)) {
                    guard.remove(&key);
                }
            }
            let _ = tx.send(Err(format!("{err:#}")));
            let _ = leader.send(Err(err));
        }
    }
}

/// Admits a new engine of `engine` at `workspace_root` and loads it. The reservation is
/// handed back with the workspace, to be held while the engine settles.
pub(crate) async fn load_as_leader(
    manager: &Arc<WorkspaceManager>,
    workspace_root: &Path,
    engine: &str,
) -> Result<(Arc<SharedWorkspace>, crate::admission::Reservation)> {
    let reservation = manager
        .admit(engine, &WorkspaceKey(workspace_root.to_path_buf()))
        .await
        .map_err(|refused| {
            tracing::warn!(workspace = ?workspace_root, engine, %refused, "🚫 [CAPACITY] refused to load a new engine");
            anyhow::Error::new(refused)
        })?;

    let _load_permit = manager
        .load_semaphore
        .acquire()
        .await
        .map_err(|e| anyhow::anyhow!("engine load semaphore closed: {e}"))?;

    tracing::info!(workspace = ?workspace_root, engine, "Leader starting workspace load");

    // The engine is chosen under one snapshot of the build-script policy, and published only
    // if the policy still reads the same once it has started: a prod-code.toml synced during
    // the start would otherwise leave ridx running under a workspace recorded as protected.
    let policy = |root: &Path| {
        engine != "rust"
            || prod_code_engine_rust::ProdCodeConfig::load(root)
                .rust
                .build_scripts
    };
    let mut attempts = 0;
    let (engines, build_scripts_allowed) = loop {
        let allowed = policy(workspace_root);
        let engines = start_engines(manager, workspace_root, engine, allowed).await?;
        if policy(workspace_root) == allowed {
            break (engines, allowed);
        }
        attempts += 1;
        drop(engines);
        if attempts >= 3 {
            anyhow::bail!(
                "the workspace's build-script policy (prod-code.toml) kept changing while its engine started"
            );
        }
        tracing::warn!(workspace = ?workspace_root,
            "the build-script policy changed while the engine started; starting it again under the new one");
    };
    let (rust_engine, go_engine, generic_engine, backend) = engines;

    let mut workspace = SharedWorkspace::new(
        workspace_root.to_path_buf(),
        engine.to_string(),
        rust_engine,
        go_engine,
        generic_engine,
        backend,
    );
    workspace.build_scripts_allowed = build_scripts_allowed;
    workspace.engine_load_semaphore = Arc::clone(&manager.load_semaphore);
    let ws = Arc::new(workspace);
    Ok((ws, reservation))
}

/// The engines a workspace of `engine` answers from, for a Rust workspace under the given
/// build-script policy: Rust Intelligence (the default) only where build scripts may run.
type Engines = (
    Option<Arc<tokio::sync::Mutex<prod_code_engine_rust::RustEngine>>>,
    Option<Arc<prod_code_engine_go::GoEngine>>,
    Option<Arc<prod_code_engine_generic::GenericLspEngine>>,
    Option<Arc<crate::backend::BackendWorker>>,
);

async fn start_engines(
    manager: &Arc<WorkspaceManager>,
    workspace_root: &Path,
    engine: &str,
    build_scripts_allowed: bool,
) -> Result<Engines> {
    // The Rust server the gateway was started with (`--rust-server`, ridx by default).
    let rust_server = prod_code_engine_generic::RustServer::configured();
    let ridx_path = prod_code_engine_generic::ridx_binary();
    start_engines_with(
        manager,
        workspace_root,
        engine,
        build_scripts_allowed,
        rust_server,
        ridx_path.as_deref(),
    )
    .await
}

/// [`start_engines`] with the configured Rust server and the `ridx` this node resolves given.
async fn start_engines_with(
    manager: &Arc<WorkspaceManager>,
    workspace_root: &Path,
    engine: &str,
    build_scripts_allowed: bool,
    rust_server: prod_code_engine_generic::RustServer,
    ridx_path: Option<&Path>,
) -> Result<Engines> {
    let wants_ridx = engine == "rust" && rust_server == prod_code_engine_generic::RustServer::Ridx;
    if wants_ridx && !build_scripts_allowed {
        tracing::info!(workspace = ?workspace_root,
            "[rust] build_scripts = false: Rust Intelligence would run them, so this workspace is served by the in-process engine");
    }
    let ridx = wants_ridx && build_scripts_allowed;
    if ridx {
        ridx_unavailable::require_ridx(ridx_path)?;
    }
    Ok(if ridx {
        // Rust Intelligence is an ordinary language server: the generic engine drives it. No
        // fallback: a ridx that does not start fails the load rather than handing the session
        // to rust-analyzer behind the selection's back.
        let config = prod_code_engine_generic::GenericLspConfig::for_rust_ridx();
        let ge = prod_code_engine_generic::GenericLspEngine::spawn(workspace_root, config)
            .await
            .map_err(|err| {
                anyhow::anyhow!("the Rust Intelligence server did not start: {err:#}")
            })?;
        tracing::info!(workspace = ?workspace_root, "Supervised GenericLspEngine (Rust ridx) active");
        (None, None, Some(Arc::new(ge)), None)
    } else if engine == "rust" {
        let (re, be) = rust::load_rust(workspace_root, &manager.rust_loader).await?;
        (re, None, None, be)
    } else if engine == "go" {
        let (ge, be) = go::load_go(workspace_root).await;
        (None, ge, None, be)
    } else if let Some(loaded) = generic::load_generic(workspace_root, engine).await {
        let (ge, be) = loaded?;
        (None, None, ge, be)
    } else {
        // No language server exists for this engine: the workspace serves sync and exec with
        // no engine, by design. A configured server that fails to start fails above (#1427).
        let be = backend::load_backend_fallback(workspace_root, engine).await;
        (None, None, None, be)
    })
}
