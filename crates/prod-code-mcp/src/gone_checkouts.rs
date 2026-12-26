/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What the client keeps of a checkout goes after the checkout has gone.
//!
//! A checkout leaves in the user's directory what each node holds of it, the node it last used
//! and what its applied edits replaced. Agents and tests make checkouts by the thousand and
//! delete them, and nobody tells the client. On one workstation this came to 2.6 GB for 12,330
//! checkouts in twelve weeks.
//!
//! What belongs to a checkout that is there stays. Clients up to 0.8.0 did not write down where a
//! checkout is. Their records go after a month without use, and a sync then compares all files
//! once. Their checkpoints stay.

use crate::cluster::PlacementStore;
use crate::exec::root_of_last_command;
use crate::sync::{cache::worktree_cache_id, receipt};
use std::collections::{HashMap, HashSet};
use std::fs::{self, DirEntry, File};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[cfg(test)]
#[path = "gone_checkouts_tests.rs"]
mod tests;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// Longer than a node keeps a copy that nobody uses. When a checkout is made again at the same
/// path, only its record knows the files that a command has left in the copy.
const WEEK: Duration = Duration::from_secs(8 * 24 * 60 * 60);
const MONTH: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// The file that says which checkout the checkpoints beside it are of.
pub(crate) const CHECKPOINTS_OF: &str = "checkout";
/// Written when a look is complete, so its time is that of the last complete one.
const LOOKED: &str = "gone-checkouts";

/// Looks once a day, on a thread that nobody waits for. What a short command leaves undone is
/// done beside the next one.
pub(crate) fn remove_when_due() {
    let user = PlacementStore::user();
    if let Some(state) = user.directory().filter(|state| is_due(state)) {
        let state = state.to_path_buf();
        // Without a thread the next sync tries again.
        let _ = std::thread::Builder::new().spawn(move || remove_once(&state));
    }
}

fn is_due(state: &Path) -> bool {
    let last = fs::metadata(state.join(LOOKED)).ok();
    let last = last.filter(|file| file.len() > 0);
    idle(
        last.and_then(|file| file.modified().ok()),
        SystemTime::now(),
    ) > DAY
}

/// One process looks at a time.
fn remove_once(state: &Path) {
    let mut options = File::options();
    options.write(true).create(true).truncate(false);
    let Ok(mut looked) = options.open(state.join(LOOKED)) else {
        return;
    };
    if looked.try_lock().is_ok() && is_due(state) {
        remove_gone(state, SystemTime::now());
        let _ = looked.write_all(b"1");
    }
}

fn remove_gone(state: &Path, now: SystemTime) {
    let places = PlacementStore::at(state.join("placement.json"));
    let mut checkouts = synced(&state.join("sync"));
    for name in places.names() {
        if let Some(root) = root_of_last_command(&name) {
            let kept = checkouts.entry(worktree_cache_id(root)).or_default();
            kept.there = kept.there.or_else(|| is_there(root));
        }
    }
    let (mut ends, mut origins) = (HashSet::new(), HashSet::new());
    for (id, kept) in &checkouts {
        let mut stays = kept.there == Some(true);
        for (file, unused) in &kept.files {
            let unused = if kept.there.is_some() { *unused } else { MONTH };
            if kept.there != Some(true) && idle(kept.used, now) > unused {
                let _ = fs::remove_file(file);
            } else {
                stays = true;
            }
        }
        if stays {
            ends.insert(&id[8..]);
            origins.extend(kept.origin.as_deref());
        }
    }
    places.retain(|name, _| {
        if let Some(root) = root_of_last_command(name) {
            return ends.contains(&worktree_cache_id(root)[8..]);
        }
        // `<folder>--<end of the id>`, with `#<language>` for a project inside the checkout. The
        // worktrees of a checkout use its place.
        name.rsplit_once("--").is_some_and(|(folder, end)| {
            let end = end.split('#').next().unwrap_or_default();
            ends.contains(end) || origins.contains(folder)
        })
    });
    for entry in entries(&state.join("checkpoints")) {
        let of = fs::read(entry.path().join(CHECKPOINTS_OF)).ok();
        let of = of.and_then(|root| serde_json::from_slice::<PathBuf>(&root).ok());
        let there = of.as_deref().and_then(is_there);
        if there == Some(false) && idle(time_of(&entry), now) > MONTH {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// What the sync of one checkout keeps.
#[derive(Default)]
struct Kept {
    /// Whether the checkout is there, if that is known.
    there: Option<bool>,
    /// The folder of the main checkout, for a worktree.
    origin: Option<String>,
    /// Each file, and after what time without use it goes when the checkout is gone.
    files: Vec<(PathBuf, Duration)>,
    used: Option<SystemTime>,
}

/// The files of the sync folder by the id of their checkout, with which their names begin.
fn synced(dir: &Path) -> HashMap<String, Kept> {
    let mut checkouts: HashMap<String, Kept> = HashMap::new();
    for entry in entries(dir) {
        let name = entry.file_name();
        let Some((id, rest)) = name.to_str().and_then(|name| name.split_at_checked(16)) else {
            continue;
        };
        if !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            continue;
        }
        let kept = checkouts.entry(id.to_string()).or_default();
        let mut unused = WEEK;
        if rest == receipt::ENDING
            && let Some((root, copy)) = receipt::read(&entry.path())
        {
            kept.there = is_there(&root);
            if let Some((origin, _)) = copy.rsplit_once("--wt-") {
                kept.origin = Some(origin.to_string());
                // `prod-code drop --path` finds the copies of a deleted worktree by this name.
                unused = MONTH;
            }
        }
        kept.used = kept.used.max(time_of(&entry));
        kept.files.push((entry.path(), unused));
    }
    checkouts
}

/// Whether the checkout at `root` is there. Not known when its disk is not attached.
fn is_there(root: &Path) -> Option<bool> {
    // A place that cannot be looked at may still hold the checkout.
    let there = root.try_exists().unwrap_or(true);
    (there || !on_a_detached_disk(root, Path::exists)).then_some(there)
}

/// Systems mount a disk in a folder under one of these, and take the folder away with the disk.
fn on_a_detached_disk(root: &Path, exists: impl Fn(&Path) -> bool) -> bool {
    [("/Volumes", 1), ("/media", 2), ("/run/media", 2)]
        .iter()
        .any(|(mounts, depth)| {
            let below = root.strip_prefix(mounts).ok();
            below.is_some_and(|below| {
                let disk: PathBuf = below.components().take(*depth).collect();
                !exists(&Path::new(mounts).join(disk))
            })
        })
}

fn entries(dir: &Path) -> impl Iterator<Item = DirEntry> {
    fs::read_dir(dir).into_iter().flatten().flatten()
}

fn time_of(entry: &DirEntry) -> Option<SystemTime> {
    entry.metadata().and_then(|file| file.modified()).ok()
}

/// A time after `now` is from a clock that was set back.
fn idle(used: Option<SystemTime>, now: SystemTime) -> Duration {
    used.map_or(Duration::MAX, |used| {
        now.duration_since(used).unwrap_or_default()
    })
}
