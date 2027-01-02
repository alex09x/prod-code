/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Apparent sizes for workspace inventory and removal reports.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Apparent bytes whose last link was removed with this copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrunedCopy {
    pub path: PathBuf,
    pub bytes: u64,
}

#[derive(Debug, Default)]
pub(super) struct FileSizes {
    single: u64,
    // Only multiply-linked files need an entry. Device numbers distinguish mounted filesystems.
    linked: HashMap<(u64, u64), Linked>,
}

#[derive(Debug)]
struct Linked {
    bytes: u64,
    links: u64,
    seen: u64,
}

impl FileSizes {
    pub(super) fn add(&mut self, meta: &std::fs::Metadata) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.nlink() > 1 {
                let file = self
                    .linked
                    .entry((meta.dev(), meta.ino()))
                    .or_insert(Linked {
                        bytes: meta.len(),
                        links: meta.nlink(),
                        seen: 0,
                    });
                file.seen += 1;
                return;
            }
        }
        self.single += meta.len();
    }

    pub(super) fn combined<'a>(sizes: impl Iterator<Item = &'a Self>) -> u64 {
        let mut seen = HashSet::new();
        let mut total = 0;
        for size in sizes {
            total += size.single;
            for (&key, file) in &size.linked {
                if seen.insert(key) {
                    total += file.bytes;
                }
            }
        }
        total
    }

    fn last_links(&self) -> u64 {
        self.single
            + self
                .linked
                .values()
                .filter(|file| file.seen == file.links)
                .map(|file| file.bytes)
                .sum::<u64>()
    }
}

/// Scan without following symlinks. File lengths do not measure disk allocation.
/// Entries that cannot be read count as zero: the number is for the log, and a copy that is
/// half unreadable must still be removable.
pub(super) fn measure(path: &Path) -> FileSizes {
    let mut total = FileSizes::default();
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
                total.add(&meta);
            }
        }
    }
    total
}

/// Count an inode only when all its names are in the tree being removed.
pub(crate) fn dir_size_bytes(path: &Path) -> u64 {
    measure(path).last_links()
}

/// Apparent bytes removed in a sweep.
pub fn total_bytes(copies: &[PrunedCopy]) -> u64 {
    copies.iter().map(|c| c.bytes).sum()
}

/// Logs one line for a sweep that removed something.
pub fn log_sweep_summary(copies: &[PrunedCopy]) {
    if copies.is_empty() {
        return;
    }
    tracing::info!(
        copies = copies.len(),
        apparent_bytes_removed = total_bytes(copies),
        "🧹 main workspace cleanup finished"
    );
}
