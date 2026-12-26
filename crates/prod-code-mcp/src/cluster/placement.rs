/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

#[cfg(test)]
#[path = "placement_tests.rs"]
mod tests;

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Placement {
    #[serde(default)]
    pub(crate) workspaces: BTreeMap<String, SocketAddr>,
}

pub(crate) fn placement_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".local/share/prod_code/placement.json"))
}

/// Where the node a checkout last used is remembered. The entry point of a process makes the
/// user's store and hands it down; a test makes one over a temporary file, so that what it
/// remembers is seen by nothing else.
#[derive(Debug, Clone, Default)]
pub struct PlacementStore {
    path: Option<PathBuf>,
}

impl PlacementStore {
    /// The user's own store, under `$HOME`; remembers nothing when there is no home.
    pub fn user() -> Self {
        Self {
            path: placement_path(),
        }
    }

    /// A store over the file at `path`.
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            path: Some(path.into()),
        }
    }

    /// The directory of the store, where the user's other state of a checkout can go.
    pub(crate) fn directory(&self) -> Option<&Path> {
        self.path.as_deref().and_then(Path::parent)
    }

    pub fn remember(&self, workspace_name: &str, node: SocketAddr) {
        remember_placement_at(self.path.as_deref(), workspace_name, node);
    }

    pub fn forget(&self, workspace_name: &str) {
        forget_placement_at(self.path.as_deref(), workspace_name);
    }

    pub fn remembered(&self, workspace_name: &str) -> Option<SocketAddr> {
        let _guard = placement_lock().lock().unwrap_or_else(|e| e.into_inner());
        load_placement_unlocked(self.path.as_deref()?)
            .workspaces
            .get(workspace_name)
            .copied()
    }

    /// Remembers that the gateway sent the checkout at `root` to `node` for `engine`. A question
    /// about a file looks under the name of its language first, so that one follows when it is
    /// there.
    pub fn remember_move(&self, root: &Path, engine: Option<&str>, node: SocketAddr) {
        let name = super::routing::placement_name(root, engine);
        self.remember(&name, node);
        if let Some(engine) = engine {
            let of_language = format!("{}#{engine}", super::routing::placement_workspace(root));
            if self.remembered(&of_language).is_some() {
                self.remember(&of_language, node);
            }
        }
    }

    /// Everything a node is remembered for.
    pub(crate) fn names(&self) -> Vec<String> {
        let placement = self.path.as_deref().map(load_placement);
        placement
            .into_iter()
            .flat_map(|placement| placement.workspaces.into_keys())
            .collect()
    }

    /// Forgets every name, with its node, for which `stays` is false.
    pub(crate) fn retain(&self, stays: impl Fn(&str, &SocketAddr) -> bool) {
        change(self.path.as_deref(), |nodes| {
            let before = nodes.len();
            nodes.retain(|name, node| stays(name, node));
            nodes.len() < before
        });
    }
}

static PLACEMENT_FILE_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
static TMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn placement_lock() -> &'static std::sync::Mutex<()> {
    PLACEMENT_FILE_LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

pub(crate) fn load_placement(path: &Path) -> Placement {
    let _guard = placement_lock().lock().unwrap_or_else(|e| e.into_inner());
    load_placement_unlocked(path)
}

fn load_placement_unlocked(path: &Path) -> Placement {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

#[cfg(test)]
pub(crate) fn save_placement(path: &Path, placement: &Placement) {
    let _guard = placement_lock().lock().unwrap_or_else(|e| e.into_inner());
    save_placement_unlocked(path, placement);
}

fn save_placement_unlocked(path: &Path, placement: &Placement) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(placement) {
        let seq = TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp_name = format!(
            ".{}.tmp.{}.{}",
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("placement.json"),
            std::process::id(),
            seq
        );
        let tmp_path = path.with_file_name(tmp_name);
        if std::fs::write(&tmp_path, &bytes).is_ok() {
            if std::fs::rename(&tmp_path, path).is_err() {
                let _ = std::fs::write(path, &bytes);
                let _ = std::fs::remove_file(&tmp_path);
            }
        } else {
            let _ = std::fs::write(path, &bytes);
        }
    }
}

/// Remember the chosen node for `workspace_name` in the placement file.
pub fn remember_placement(workspace_name: &str, node: SocketAddr) {
    remember_placement_at(placement_path().as_deref(), workspace_name, node);
}

/// How long a change waits for another process that has the lock. A stopped process keeps it.
const LOCK_WAIT: Duration = Duration::from_millis(500);

/// Lets `change` edit the remembered nodes and saves them when it returns true. Every process of
/// the user writes this one file, and without a lock between them two that change it at the same
/// time keep the change of one.
fn change(path: Option<&Path>, change: impl FnOnce(&mut BTreeMap<String, SocketAddr>) -> bool) {
    if let Some(path) = path {
        // First, so that nobody in this process waits along with this change.
        let _lock = lock_between_processes(path);
        let _guard = placement_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut placement = load_placement_unlocked(path);
        if change(&mut placement.workspaces) {
            save_placement_unlocked(path, &placement);
        }
    }
}

/// The lock is on a file of its own, because a change replaces the file with the nodes. Without
/// one, on a file system that has no locks or after [`LOCK_WAIT`], the change is made all the same.
fn lock_between_processes(path: &Path) -> Option<std::fs::File> {
    std::fs::create_dir_all(path.parent()?).ok()?;
    let mut options = std::fs::File::options();
    let lock = options.create(true).truncate(false).write(true);
    let lock = lock.open(path.with_extension("lock")).ok()?;
    let started = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => return Some(lock),
            Err(std::fs::TryLockError::WouldBlock) if started.elapsed() < LOCK_WAIT => {
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(_) => return None,
        }
    }
}

fn remember_placement_at(path: Option<&Path>, workspace_name: &str, node: SocketAddr) {
    // Nearly every command remembers the node it was on already.
    if path.is_some_and(|path| load_placement(path).workspaces.get(workspace_name) == Some(&node)) {
        return;
    }
    change(path, |nodes| {
        nodes.insert(workspace_name.to_string(), node) != Some(node)
    });
}

/// Remove a stale remembered placement for `workspace_name` from the placement file.
pub fn forget_placement(workspace_name: &str) {
    forget_placement_at(placement_path().as_deref(), workspace_name);
}

fn forget_placement_at(path: Option<&Path>, workspace_name: &str) {
    change(path, |nodes| nodes.remove(workspace_name).is_some());
}

/// The remembered placement of `workspace_name`, if any.
pub fn remembered_node(workspace_name: &str) -> Option<SocketAddr> {
    let _guard = placement_lock().lock().unwrap_or_else(|e| e.into_inner());
    let path = placement_path()?;
    load_placement_unlocked(&path)
        .workspaces
        .get(workspace_name)
        .copied()
}
