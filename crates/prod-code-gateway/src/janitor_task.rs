/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use crate::*;

#[cfg(test)]
mod tests;

/// Periodically unloads idle engines and prunes stale worktree workspace directories.
/// How long an engine may sit idle on a host short of memory before it is unloaded, however
/// long `--idle-evict-secs` lets it stay otherwise (#396).
pub(crate) const PRESSURE_EVICT_IDLE: Duration = Duration::from_secs(300);

/// Why a session is told to move when the node it is on is short of memory.
pub(crate) const EVACUATION_REASON: &str = "evacuating node under memory pressure";

/// After how long idle engines are unloaded: `--idle-evict-secs` (0 keeps them), cut to
/// [`PRESSURE_EVICT_IDLE`] while the host is short of memory, even when eviction is off.
pub(crate) fn evict_after(idle_evict_secs: u64, memory_short: bool) -> Option<Duration> {
    let configured = (idle_evict_secs > 0).then(|| Duration::from_secs(idle_evict_secs));
    if memory_short {
        Some(configured.map_or(PRESSURE_EVICT_IDLE, |c| c.min(PRESSURE_EVICT_IDLE)))
    } else {
        configured
    }
}

pub(crate) async fn janitor(
    state: Arc<ServerState>,
    idle_evict_secs: u64,
    prune_worktree_secs: u64,
    prune_workspace_secs: u64,
    prune_below_free_percent: u64,
) {
    janitor_with_probe(
        state,
        idle_evict_secs,
        prune_worktree_secs,
        prune_workspace_secs,
        prune_below_free_percent,
        Duration::from_secs(60),
        memory::host_resources,
    )
    .await;
}

/// The probe each sweep reads the host's memory and disk through.
type HostProbe = Box<dyn Fn(&Path) -> prod_code_protocol::HostResources + Send + Sync>;

async fn janitor_with_probe(
    state: Arc<ServerState>,
    idle_evict_secs: u64,
    prune_worktree_secs: u64,
    prune_workspace_secs: u64,
    prune_below_free_percent: u64,
    period: Duration,
    host_resources: impl Fn(&Path) -> prod_code_protocol::HostResources + Send + Sync + 'static,
) {
    // The loop takes a boxed probe so it is compiled once: a generic loop would be one copy per
    // probe type, and the production copy would never run under the tests.
    janitor_loop(
        state,
        idle_evict_secs,
        prune_worktree_secs,
        prune_workspace_secs,
        prune_below_free_percent,
        period,
        Box::new(host_resources),
    )
    .await;
}

async fn janitor_loop(
    state: Arc<ServerState>,
    idle_evict_secs: u64,
    prune_worktree_secs: u64,
    prune_workspace_secs: u64,
    prune_below_free_percent: u64,
    period: Duration,
    host_resources: HostProbe,
) {
    let mut ticker = tokio::time::interval(period);
    ticker.tick().await;
    let mut was_short: Option<String> = None;
    // The workspaces already asked to move while the node has been short this time. Each is
    // asked once: asked every sweep, the first one whose sessions stayed kept the others,
    // whose sessions could have moved, from ever being asked (#2018).
    let mut asked_to_move: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    let mut tick_counter: u64 = 0;
    let mut sizes = workspace::CopySizes::default();
    loop {
        ticker.tick().await;
        tick_counter = tick_counter.wrapping_add(1);

        // An engine installed while the daemon runs is picked up here, on a thread that is
        // allowed to block, instead of by the next request that needs the list.
        let _ = tokio::task::spawn_blocking(refresh_available_engines).await;

        // What the copies take on the disk: the ones that may have grown are measured again.
        let storage_root_dir = state.storage_root.clone();
        let mut measured = std::mem::take(&mut sizes);
        sizes = tokio::task::spawn_blocking(move || {
            measured.refresh(&storage_root_dir, std::time::SystemTime::now());
            measured
        })
        .await
        .unwrap_or_default();
        metrics::snapshot::update_workspaces_storage_bytes(sizes.total());

        // Periodic telemetry snapshot collection
        let node = state.metrics.node();
        let active_sessions = state.active_sessions.load(Ordering::Relaxed);
        let workspace_count = state.workspace_manager.loaded_count().await;
        let engine_count = state.advertised_engines().len();
        let running_cmds_count = running_commands().len();
        let snapshot = metrics::collect_host_snapshot(
            &node,
            &state.storage_root,
            active_sessions,
            workspace_count,
            engine_count,
            running_cmds_count,
        )
        .await;
        state.metrics.record_snapshot(snapshot);

        // Bounded retention pruning
        let pruned = state.metrics.prune_retention(
            metrics::DEFAULT_METRICS_RETENTION_DAYS,
            metrics::MAX_METRICS_STORAGE_BYTES,
        );
        if pruned > 0 {
            tracing::info!(pruned, "janitor: cleaned up expired metric logs");
        }

        // Periodic toolchain inventory collection (every ~hour or when uninitialized)
        if state.metrics.toolchain_inventory().is_none() || tick_counter.is_multiple_of(60) {
            let inv_node = node.clone();
            let inv_engines = state.advertised_engines();
            let inv = tokio::task::spawn_blocking(move || {
                metrics::collect_toolchain_inventory(&inv_node, &inv_engines)
            })
            .await
            .ok();
            if let Some(inv) = inv {
                state.metrics.record_inventory(inv);
            }
        }
        // The memory and disk watchdog (#396): placement already keeps new workspaces off a
        // node that is short; the log says when it starts and stops being short.
        let host = host_resources(&state.storage_root);
        let short = host.pressure();
        match (&was_short, &short) {
            (None, Some(why)) => tracing::warn!(
                %why,
                "⚠️ [PRESSURE] this node is short: new workspaces go to other nodes"
            ),
            (Some(_), None) => {
                tracing::info!(now = %host.describe(), "✅ [PRESSURE] this node has room again")
            }
            _ => {}
        }
        was_short = short;
        if was_short.is_none() {
            asked_to_move.clear();
        }
        if was_short.is_some() {
            let view = state.cluster_view().await;
            let own_addr = state.advertise.read().await.clone();
            let ws_summary = state
                .workspace_manager
                .loaded_workspaces_for_rebalance()
                .await;
            for (ws, active) in ws_summary {
                if active > 0 && !asked_to_move.contains(&ws.root) {
                    let ws_name = ws
                        .root
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let os = if ws.engine == "swift" {
                        Some("macos".to_string())
                    } else {
                        None
                    };
                    let place_req = PlaceRequest {
                        workspace_name: ws_name,
                        engine: Some(ws.engine.clone()),
                        os,
                        rebalance_active: true,
                    };
                    let place_resp = place_in(&place_req, view.clone());
                    if let Some(target) = place_resp.node {
                        if target != own_addr && target != view.this_node {
                            let notified = ws.trigger_rebalance(
                                target.clone(),
                                Some(EVACUATION_REASON.to_string()),
                            );
                            if notified > 0 {
                                asked_to_move.insert(ws.root.clone());
                                tracing::info!(
                                    workspace = %ws.root.display(),
                                    target = %target,
                                    notified,
                                    "rebalanced active workspace to compatible peer under host pressure"
                                );
                                break;
                            }
                        }
                    }
                }
            }
        }
        let memory_short = host
            .memory_used_share()
            .is_some_and(|used| used > prod_code_protocol::MEMORY_PRESSURE_USED);
        if let Some(after) = evict_after(idle_evict_secs, memory_short) {
            let evicted = state.workspace_manager.evict_idle(after).await;
            for root in evicted {
                tracing::info!(workspace = %root.display(), idle_secs = after.as_secs(), memory_short, "💤 [EVICT] unloaded idle workspace engine");
            }
        }
        if prune_worktree_secs > 0 {
            let pruned = workspace::prune_stale_worktree_dirs(
                &state.storage_root,
                std::time::Duration::from_secs(prune_worktree_secs),
                &state.workspace_manager,
            )
            .await;
            for path in pruned {
                state.search_indexes.forget(&path);
            }
        }
        if prune_workspace_secs > 0 {
            let pruned = workspace::prune_stale_main_workspace_dirs(
                &state.storage_root,
                std::time::Duration::from_secs(prune_workspace_secs),
                std::time::Duration::from_secs(prune_worktree_secs),
                &state.workspace_manager,
            )
            .await;
            for copy in pruned {
                state.search_indexes.forget(&copy.path);
            }
        }
        if prune_below_free_percent > 0 {
            let min_free = prune_below_free_percent as f64 / 100.0;
            let sweep = workspace::prune_for_space(
                &state.storage_root,
                min_free,
                prune_workspace_secs > 0,
                &state.workspace_manager,
                workspace::free_share,
            )
            .await;
            for path in &sweep.removed {
                state.search_indexes.forget(path);
                if let Some(recent) = state.workspace_manager.recent.get() {
                    recent.forget(path);
                }
            }
            sweep.log(min_free, &sizes);
        }
        if state.build_cache_ram {
            let build_cache_base = state.build_cache_dir.clone().unwrap_or_else(|| {
                if Path::new("/dev/shm").is_dir() {
                    PathBuf::from("/dev/shm/prod-code-build")
                } else {
                    PathBuf::from("/tmp/prod-code-build")
                }
            });
            let _ = tokio::task::spawn_blocking(move || sweep_ram_build_caches(&build_cache_base))
                .await;
        }
        let _ = tokio::task::spawn_blocking(|| {
            let _ = python_cache::prune_stale_stub_cache(
                std::time::Duration::from_secs(7 * 86400),
                5 * 1024 * 1024 * 1024,
            );
            let _ = swift_cache::prune_stale_module_cache(
                std::time::Duration::from_secs(7 * 86400),
                10 * 1024 * 1024 * 1024,
            );
            let _ = ts_cache::prune_stale_types_cache(
                std::time::Duration::from_secs(7 * 86400),
                5 * 1024 * 1024 * 1024,
            );
        })
        .await;
    }
}
