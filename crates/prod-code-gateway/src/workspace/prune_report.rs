/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Accounting for the idle-copy cleanup: how many bytes each removed main copy returned, and the
//! one summary line of a sweep.

use std::path::{Path, PathBuf};

/// A main workspace copy the cleanup removed, and the bytes it returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrunedCopy {
    pub path: PathBuf,
    pub bytes: u64,
}

/// The apparent size of every file below `path` (symlinks are counted as links, not followed).
/// Entries that cannot be read count as zero: the number is for the log, and a copy that is
/// half unreadable must still be removable.
pub fn dir_size_bytes(path: &Path) -> u64 {
    let mut total = 0u64;
    let mut pending = vec![path.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.path().symlink_metadata() else {
                continue;
            };
            if meta.is_dir() {
                pending.push(entry.path());
            } else {
                total += meta.len();
            }
        }
    }
    total
}

/// The bytes returned by `copies` together.
pub fn total_bytes(copies: &[PrunedCopy]) -> u64 {
    copies.iter().map(|c| c.bytes).sum()
}

/// Logs one line for a sweep that removed something: the number of copies and the bytes returned.
pub fn log_sweep_summary(copies: &[PrunedCopy]) {
    if copies.is_empty() {
        return;
    }
    tracing::info!(
        copies = copies.len(),
        bytes_returned = total_bytes(copies),
        "🧹 main workspace cleanup finished"
    );
}
