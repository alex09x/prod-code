/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// Unique identifier for a shared workspace based on its canonical root.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WorkspaceKey(pub PathBuf);

/// Tests can delay the startup boundary without starting a language server.
#[cfg(test)]
pub type RustLoader = std::sync::Arc<dyn Fn(&std::path::Path) -> anyhow::Result<()> + Send + Sync>;

/// How a sync changed a file on disk, numbered as LSP's `FileChangeType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchedChange {
    Created = 1,
    Changed = 2,
    Deleted = 3,
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Default bound on concurrent cold engine loads (#408).
/// On high-core nodes (e.g. 128 cores), loading 16 engines simultaneously starves CPU and I/O caches
/// and drives first-query response times past timeouts. Limiting in-flight loads ensures the first
/// workspaces load quickly and answer within their budget.
pub fn default_max_concurrent_engine_loads() -> usize {
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    if cpus >= 32 {
        8
    } else if cpus >= 8 {
        4
    } else {
        2
    }
}
