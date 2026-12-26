/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Making room on a node whose disk is low. Idle copies go until enough space is free: worktree
//! copies first, then copies of main checkouts, and in each group the pinned ones last. A pin
//! chooses the node that serves a checkout; it does not reserve disk there for ever (#2419).
//!
//! A copy stays while a session, a command or a loaded engine uses it, while it was used not long
//! ago, while a worktree copy depends on it, and while it holds files that only this node has.
//! What stays is named with its reason when the disk is still low afterwards (#2418).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::base_link::is_worktree_of;
use super::copy_sizes::CopySizes;
use super::exec_created::holds_node_files;
use super::manager::WorkspaceManager;
use super::pin_marker::is_pinned;
use super::prune::{LAST_USED_MARKER, idle_for, in_use};
use super::prune_report::dir_size_bytes;
use super::usage::{claim_for_removal, remove_leftover_tombstones, remove_tombstone};

/// How long an unpinned worktree copy must have gone unused before it may be removed to free
/// space: one in use between two sessions stays.
pub(crate) const SPACE_PRUNE_MIN_IDLE: Duration = Duration::from_secs(3600);

/// The same for a pinned worktree copy and for the copy of a main checkout, which hold a build
/// somebody comes back to. On a disk so full that the node refuses commands, such a checkout
/// cannot run anything there either, and [`SPACE_PRUNE_MIN_IDLE`] is enough.
pub(crate) const SPACE_LONG_IDLE: Duration = Duration::from_secs(86_400);

/// Why a copy stays although the disk is low.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Why {
    InUse,
    /// Used not long ago; the time after which it may go.
    Recent(Duration),
    /// A worktree copy on this node belongs to it.
    HasWorktrees,
    /// A command made files in it that its checkout never had.
    NodeFiles,
    /// It has no record of its last use, so it may be something else than a copy.
    Unknown,
    /// The node keeps main copies (`--prune-workspace-secs 0`).
    Setting,
    Failed,
}

impl Why {
    /// Copies kept for the same kind of reason are counted together.
    fn group(self) -> &'static str {
        match self {
            Self::InUse => "in use",
            Self::Recent(_) => "used not long ago",
            Self::HasWorktrees => "with worktree copies",
            Self::NodeFiles => "with files only this node has",
            Self::Unknown => "without a record of their last use",
            Self::Setting => "kept by --prune-workspace-secs 0",
            Self::Failed => "not removed because of an error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptCopy {
    pub path: PathBuf,
    pub worktree: bool,
    pub why: Why,
}

/// What one look at a low disk came to.
#[derive(Debug, Default)]
pub struct SpaceSweep {
    pub removed: Vec<PathBuf>,
    /// The copies that stay, all of them, when the disk is still low at the end.
    pub kept: Vec<KeptCopy>,
    /// The free share at the end; `None` when nothing had to be done.
    pub still_low: Option<f64>,
}

fn is_worktree_name(name: &str) -> bool {
    name.contains("--wt-")
}

/// The directories of `storage_root` that are copies, not links and not hidden.
fn copies(storage_root: &Path) -> Vec<(PathBuf, bool)> {
    let Ok(entries) = std::fs::read_dir(storage_root) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            (!name.starts_with('.') && name != "lost+found")
                .then(|| (entry.path(), is_worktree_name(&name)))
        })
        .collect()
}

/// Why the copy at `path` stays on a disk with the share `free`, apart from its users. Read from
/// the disk each time: it decides a removal only under the claim lock.
fn why_kept(path: &Path, worktree: bool, free: f64) -> Option<Why> {
    if !worktree && !path.join(LAST_USED_MARKER).exists() {
        return Some(Why::Unknown);
    }
    let short_wait = worktree && !is_pinned(path) || free < prod_code_protocol::STORAGE_REFUSE_FREE;
    let limit = if short_wait {
        SPACE_PRUNE_MIN_IDLE
    } else {
        SPACE_LONG_IDLE
    };
    let idle = idle_for(path, SystemTime::now());
    if idle < limit {
        return Some(Why::Recent(limit - idle));
    }
    if worktree {
        return None;
    }
    let has_worktrees = path.parent().is_some_and(|storage_root| {
        copies(storage_root)
            .iter()
            .any(|(other, worktree)| *worktree && is_worktree_of(other, path))
    });
    if has_worktrees {
        Some(Why::HasWorktrees)
    } else if holds_node_files(path) {
        Some(Why::NodeFiles)
    } else {
        None
    }
}

/// Removes idle copies, the longest unused first, while the storage filesystem has less than
/// `min_free` (a share of its size) free. They are rebuildable: a client that comes back sends
/// its files again. Forty-seven worktree copies filled a 913 GB disk in two days, and the full
/// disk then truncated synced files (#385, #386). `main_copies` allows the copies of main
/// checkouts too. `free` reads the free share.
pub async fn prune_for_space(
    storage_root: &Path,
    min_free: f64,
    main_copies: bool,
    manager: &WorkspaceManager,
    free: impl Fn(&Path) -> Option<f64>,
) -> SpaceSweep {
    let mut sweep = SpaceSweep::default();
    remove_leftover_tombstones(storage_root);
    let Some(mut share) = free(storage_root) else {
        return sweep;
    };
    if share >= min_free {
        return sweep;
    }
    let now = SystemTime::now();
    let mut candidates = copies(storage_root);
    // Clients use copies meanwhile, so the order is made from one reading of each.
    candidates.sort_by_cached_key(|(path, worktree)| {
        let idle = std::cmp::Reverse(idle_for(path, now));
        (!worktree, is_pinned(path), idle)
    });
    for (path, worktree) in candidates {
        if share >= min_free {
            return sweep;
        }
        // Each is looked at when its turn comes, and once more in the step that takes it away:
        // it may have been entered or loaded while an earlier one was deleted (#1524).
        let kept = if !worktree && !main_copies {
            Some(Why::Setting)
        } else if in_use(manager, &path).await {
            Some(Why::InUse)
        } else if let Some(why) = why_kept(&path, worktree, share) {
            Some(why)
        } else if let Some(tombstone) =
            claim_for_removal(&path, |p| why_kept(p, worktree, share).is_none())
        {
            remove(&path, tombstone, storage_root, &mut share, &free).await
        } else {
            Some(why_kept(&path, worktree, share).unwrap_or(Why::InUse))
        };
        match kept {
            Some(why) => sweep.kept.push(KeptCopy {
                path,
                worktree,
                why,
            }),
            None => sweep.removed.push(path),
        }
    }
    sweep.still_low = (share < min_free).then_some(share);
    sweep
}

/// Deletes a copy that was moved aside and reads the free share again.
async fn remove(
    path: &Path,
    tombstone: PathBuf,
    storage_root: &Path,
    share: &mut f64,
    free: &impl Fn(&Path) -> Option<f64>,
) -> Option<Why> {
    let idle = idle_for(&tombstone, SystemTime::now());
    // A build directory of a hundred gigabytes takes minutes.
    let deleted = tokio::task::spawn_blocking(move || {
        let bytes = dir_size_bytes(&tombstone);
        remove_tombstone(&tombstone).map(|()| bytes)
    });
    let result = deleted
        .await
        .unwrap_or_else(|panicked| Err(std::io::Error::other(panicked)));
    crate::sync::config_meta::remove_workspace(path);
    let before = *share;
    *share = free(storage_root).unwrap_or(before);
    match result {
        Ok(bytes) => {
            tracing::info!(
                workspace = %path.display(),
                idle_hours = idle.as_secs() / 3600,
                bytes_returned = bytes,
                free_before = %percent(before),
                free_after = %percent(*share),
                "🧹 pruned an idle workspace copy to free disk space"
            );
            None
        }
        Err(error) => {
            tracing::warn!(%error, workspace = %path.display(), "failed to prune a workspace copy");
            Some(Why::Failed)
        }
    }
}

fn percent(share: f64) -> String {
    format!("{:.1}%", share * 100.0)
}

impl SpaceSweep {
    /// Says what stays and why, when the disk is still low.
    pub fn log(&self, min_free: f64, sizes: &CopySizes) {
        if let Some(share) = self.still_low {
            tracing::warn!(
                free = %percent(share),
                wanted = %percent(min_free),
                copies_together = %size_text(sizes.total()),
                kept = %self.kept_text(sizes),
                "storage is still low on space after pruning idle copies"
            );
        }
    }

    /// The copies that stay, counted by reason, with their size where it is known.
    pub fn kept_text(&self, sizes: &CopySizes) -> String {
        let mut parts = Vec::new();
        for (worktree, label) in [(false, "main copies"), (true, "worktree copies")] {
            let mut kept: Vec<_> = self
                .kept
                .iter()
                .filter(|k| k.worktree == worktree)
                .collect();
            kept.sort_by_key(|copy| copy.why);
            let groups: Vec<String> = kept
                .chunk_by(|a, b| a.why.group() == b.why.group())
                .map(|group| group_text(group, sizes))
                .collect();
            if !groups.is_empty() {
                parts.push(format!("{label}: {}", groups.join(", ")));
            }
        }
        if parts.is_empty() {
            "none".to_string()
        } else {
            parts.join("; ")
        }
    }
}

fn group_text(group: &[&KeptCopy], sizes: &CopySizes) -> String {
    let known: Vec<u64> = group.iter().filter_map(|c| sizes.of(&c.path)).collect();
    let mut notes = Vec::new();
    if !known.is_empty() {
        notes.push(size_text(known.iter().sum()));
    }
    // Sorted by the time left: the first is the one that can go first.
    if let Some(Why::Recent(wait)) = group.first().map(|copy| copy.why) {
        let minutes = wait.as_secs().div_ceil(60);
        let wait = if minutes < 120 {
            format!("{minutes} min")
        } else {
            format!("{} h", minutes.div_ceil(60))
        };
        notes.push(format!("the first can go in {wait}"));
    }
    let notes = if notes.is_empty() {
        String::new()
    } else {
        format!(" ({})", notes.join(", "))
    };
    format!("{} {}{notes}", group.len(), group[0].why.group())
}

fn size_text(bytes: u64) -> String {
    let mib = bytes as f64 / f64::from(1 << 20);
    if mib < 1024.0 {
        format!("{mib:.0} MiB")
    } else {
        format!("{:.1} GiB", mib / 1024.0)
    }
}
