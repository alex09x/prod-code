/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::prebuild::{Prebuilt, run_prebuild};
use super::{Ahead, Outcome, RecentWorkspaces, WarmupConfig, restore};
use crate::metrics::Metrics;
use crate::workspace::WorkspaceManager;
use prod_code_protocol::OperationMetric;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How long after the start the first load waits: the clients that were connected come back
/// first, and what they ask for is not made to queue behind what nobody has asked for.
const START_DELAY: Duration = Duration::from_secs(5);

/// How long the next load waits for the index of the one before.
const INDEXED_WITHIN: Duration = Duration::from_secs(900);

/// How long it waits after that for the build to go out of the average load of a minute.
const CALM_WITHIN: Duration = Duration::from_secs(60);

/// Waits until the server of the workspace at `root` has built its index, and says whether it was
/// building one. After an update of Rust Intelligence every index is built anew. The loads were
/// over once the servers had started, so four builds of everything ran at once.
async fn indexed(manager: &WorkspaceManager, root: &std::path::Path) -> bool {
    let started = tokio::time::Instant::now();
    let mut has_built = false;
    while started.elapsed() < INDEXED_WITHIN {
        // Asked for anew, so that the wait keeps no engine that was unloaded meanwhile.
        let is_at_it = match manager.get_loaded(root).await {
            Some(workspace) => workspace.is_indexing(),
            // A client loads it.
            None => manager.is_loaded(root).await,
        };
        if !is_at_it {
            break;
        }
        has_built = true;
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    has_built
}

/// Whether the node is still busy after `within`. It is asked until it is not.
async fn stays_busy(is_busy: impl Fn() -> bool, within: Duration) -> bool {
    let started = tokio::time::Instant::now();
    while is_busy() {
        if started.elapsed() >= within {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(500).min(within / 10)).await;
    }
    false
}

/// The load, as a share of the cores, above which the node counts as busy.
fn busy_threshold(config: &WarmupConfig, cores: usize) -> f64 {
    f64::from(config.skip_above_load_percent) / 100.0 * cores.max(1) as f64
}

/// The metrics event of one outcome: `category=warmup`, `method=restore`.
fn event(node: &str, entry: &super::Recent, outcome: &Outcome) -> OperationMetric {
    let mut metric = OperationMetric::new(node, "warmup", "restore");
    metric.engine = entry.engine.clone();
    metric.workspace = entry
        .root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    match outcome {
        Outcome::Loaded(took) => metric.duration_ms = took.as_millis() as u64,
        Outcome::Skipped(skip) => {
            metric.ok = false;
            metric.error_class = Some(skip.as_str().to_string());
        }
        Outcome::Failed(_) => {
            metric.ok = false;
            metric.error_class = Some("load_failed".to_string());
        }
    }
    metric
}

/// The metrics event of a prebuild command: `category=warmup`, `method=prebuild`.
fn prebuild_event(
    node: &str,
    entry: &super::Recent,
    outcome: &Prebuilt,
    took: std::time::Duration,
) -> OperationMetric {
    let mut metric = OperationMetric::new(node, "warmup", "prebuild");
    metric.engine = entry.engine.clone();
    metric.workspace = entry
        .root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    // The time it ran counts whatever the outcome: a build stopped at its budget is not 0 ms.
    metric.duration_ms = took.as_millis() as u64;
    if let Some(class) = outcome.error_class() {
        metric.ok = false;
        metric.error_class = Some(class.to_string());
    }
    metric
}

/// Loads again the workspaces that were in use before the restart, as `config` says, and
/// records what became of each as a metrics event.
pub(crate) async fn run(
    manager: Arc<WorkspaceManager>,
    metrics: Arc<Metrics>,
    node: String,
    recent: Arc<RecentWorkspaces>,
    config: WarmupConfig,
) {
    if !config.after_restart {
        return;
    }
    tokio::time::sleep(START_DELAY).await;
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let threshold = busy_threshold(&config, cores);
    let is_busy = move || crate::memory::load_average_1m().is_some_and(|load| load > threshold);
    // A build of an index takes every core. The workspaces behind it were left out for its load.
    let has_built = Arc::new(AtomicBool::new(false));
    let busy = || {
        let built = has_built.swap(false, Ordering::Relaxed);
        stays_busy(is_busy, if built { CALM_WITHIN } else { Duration::ZERO })
    };
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    restore(
        &config,
        &recent,
        now_ms,
        busy,
        |entry| {
            let manager = Arc::clone(&manager);
            let has_built = Arc::clone(&has_built);
            let metrics = Arc::clone(&metrics);
            let node = node.clone();
            // The language's prebuild command, if it has one: the build that writes the index
            // its server answers from, run once the workspace is loaded.
            let prebuild = config
                .prebuild(&entry.engine)
                .map(|(command, budget)| (command.to_vec(), budget));
            async move {
                let ahead = manager.load_ahead(&entry.root, &entry.engine).await?;
                // A client can have loaded it meanwhile, or its worktree.
                if indexed(&manager, &entry.root).await {
                    has_built.store(true, Ordering::Relaxed);
                }
                if ahead == Ahead::Loaded
                    && let Some((command, budget)) = prebuild
                {
                    let (outcome, took) = run_prebuild(&entry.root, &command, budget).await;
                    match &outcome {
                        Prebuilt::Done => tracing::info!(
                            workspace = ?entry.root, engine = %entry.engine, took_ms = took.as_millis() as u64,
                            "prebuild command done"
                        ),
                        other => tracing::warn!(
                            workspace = ?entry.root, engine = %entry.engine, outcome = ?other,
                            "prebuild command did not finish cleanly"
                        ),
                    }
                    metrics.record_operation(prebuild_event(&node, &entry, &outcome, took));
                }
                Ok(ahead)
            }
        },
        |entry, outcome| {
            match &outcome {
                Outcome::Loaded(took) => tracing::info!(
                    workspace = ?entry.root, engine = %entry.engine, took_ms = took.as_millis() as u64,
                    "loaded again after the restart"
                ),
                Outcome::Skipped(skip) => tracing::info!(
                    workspace = ?entry.root, engine = %entry.engine, reason = skip.as_str(),
                    "not loaded again after the restart"
                ),
                Outcome::Failed(error) => tracing::warn!(
                    workspace = ?entry.root, engine = %entry.engine, %error,
                    "could not load again after the restart"
                ),
            }
            metrics.record_operation(event(&node, entry, &outcome));
        },
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::warmup::{Recent, Skip};

    /// The build of an index keeps the average load up for half a minute after it.
    #[tokio::test]
    async fn a_node_that_calms_down_in_time_is_not_busy() {
        fn calms_after(questions: usize) -> impl Fn() -> bool {
            let asked = std::sync::atomic::AtomicUsize::new(0);
            move || asked.fetch_add(1, Ordering::Relaxed) < questions
        }
        let moment = Duration::from_millis(1);
        assert!(!stays_busy(calms_after(3), moment * 1000).await);
        assert!(stays_busy(calms_after(usize::MAX), moment).await);
        assert!(
            stays_busy(calms_after(1), Duration::ZERO).await,
            "nothing is waited for"
        );
        assert!(!stays_busy(calms_after(0), Duration::ZERO).await);
    }

    #[test]
    fn the_busy_threshold_is_a_share_of_the_cores() {
        let config = WarmupConfig::default();
        assert!((busy_threshold(&config, 32) - 25.6).abs() < 1e-9);
        assert!(
            (busy_threshold(&config, 0) - 0.8).abs() < 1e-9,
            "no cores counts as one"
        );
    }

    #[test]
    fn an_outcome_becomes_a_low_cardinality_event() {
        let entry = Recent {
            root: "/storage/workspaces/proj".into(),
            engine: "rust".into(),
            last_used_ms: 1,
        };
        let loaded = event(
            "node",
            &entry,
            &Outcome::Loaded(Duration::from_millis(1500)),
        );
        assert_eq!(
            (
                loaded.category.as_str(),
                loaded.method.as_str(),
                loaded.engine.as_str()
            ),
            ("warmup", "restore", "rust")
        );
        assert_eq!((loaded.ok, loaded.duration_ms), (true, 1500));
        assert_eq!(
            loaded.workspace.as_deref(),
            Some("proj"),
            "a name, not a path"
        );

        let busy = event("node", &entry, &Outcome::Skipped(Skip::Busy));
        assert!(!busy.ok);
        assert_eq!(busy.error_class.as_deref(), Some("skipped_busy"));

        let failed = event("node", &entry, &Outcome::Failed("no memory".into()));
        assert_eq!(failed.error_class.as_deref(), Some("load_failed"));
        assert!(
            !format!("{failed:?}").contains("no memory"),
            "the cause stays in the log"
        );
    }
}
