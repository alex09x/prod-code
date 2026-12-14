/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use crate::sync::entry::stable_hash;
use crate::sync::types::{SyncCache, WorkspaceIdentity};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Derives the server workspace identity of `dir`: the name of its copy on a node.
///
/// A plain checkout is named `<folder>--<hash>`, the hash taken over its whole canonical path,
/// so two checkouts that share a folder name never share a copy. A git worktree is named
/// `<origin folder>--wt-<hash>` and its `base` is the origin checkout's own identity name.
pub fn workspace_identity(dir: &Path) -> WorkspaceIdentity {
    let canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if let Some(origin) = worktree_origin(&canonical) {
        let hash = path_hash(&canonical);
        return WorkspaceIdentity {
            name: format!("{}--wt-{hash:08x}", folder_name(&origin)),
            base: Some(plain_checkout_name(&origin)),
        };
    }
    WorkspaceIdentity {
        name: plain_checkout_name(&canonical),
        base: None,
    }
}

fn folder_name(canonical: &Path) -> &str {
    canonical
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("workspace")
}

pub(super) fn path_hash(canonical: &Path) -> u32 {
    stable_hash(canonical.to_string_lossy().as_bytes()) as u32
}

/// The node copy name of a plain (non-worktree) checkout at the canonical path `canonical`.
pub(crate) fn plain_checkout_name(canonical: &Path) -> String {
    format!("{}--{:08x}", folder_name(canonical), path_hash(canonical))
}

/// The canonical path of the checkout a worktree at `canonical` belongs to: the directory
/// above the `.git` directory named in its `.git` file's `gitdir:` line.
fn worktree_origin(canonical: &Path) -> Option<PathBuf> {
    let dot_git = canonical.join(".git");
    if !dot_git.is_file() {
        return None;
    }
    let content = std::fs::read_to_string(&dot_git).ok()?;
    for line in content.lines() {
        let Some(gitdir) = line.trim().strip_prefix("gitdir:") else {
            continue;
        };
        let joined = canonical.join(gitdir.trim());
        let gitdir_path = std::fs::canonicalize(&joined).unwrap_or(joined);
        let mut cur = gitdir_path.as_path();
        while let Some(parent) = cur.parent() {
            if cur.file_name().is_some_and(|n| n == ".git") && parent.file_name().is_some() {
                return Some(parent.to_path_buf());
            }
            cur = parent;
        }
    }
    None
}

/// The node copy names that belong to the repository of `dir`: its own identity name, the
/// origin checkout's, and those of the origin's registered git worktrees whose `base` is that
/// origin's identity. A copy of another repository with the same folder name is never listed.
pub fn related_copy_names(dir: &Path) -> HashSet<String> {
    let identity = workspace_identity(dir);
    let canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let origin = worktree_origin(&canonical).unwrap_or(canonical);
    let origin_name = plain_checkout_name(&origin);
    let mut names: HashSet<String> = identity.base.into_iter().collect();
    names.insert(identity.name);
    names.insert(origin_name.clone());
    let Ok(entries) = std::fs::read_dir(origin.join(".git").join("worktrees")) else {
        return names;
    };
    for entry in entries.flatten() {
        // `gitdir` names the worktree's `.git` file; the worktree is the folder holding it.
        let Ok(gitdir) = std::fs::read_to_string(entry.path().join("gitdir")) else {
            continue;
        };
        let Some(worktree) = Path::new(gitdir.trim()).parent() else {
            continue;
        };
        let other = workspace_identity(worktree);
        if other.base.as_deref() == Some(origin_name.as_str()) {
            names.insert(other.name);
        }
    }
    names
}

fn cache_dir() -> PathBuf {
    let cache_dir = std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join(".local/share/prod_code/sync"))
        .unwrap_or_else(|| std::env::temp_dir().join("prod_code_sync_cache"));
    let _ = std::fs::create_dir_all(&cache_dir);
    cache_dir
}

pub(super) fn worktree_cache_id(root: &Path) -> String {
    let canonical_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    format!(
        "{:016x}",
        stable_hash(canonical_root.to_string_lossy().as_bytes())
    )
}

/// The watermark file for `root` as seen by gateway `node` (`host:port`; empty for the
/// node-less legacy watermark used by tests). Every gateway holds its own copy of the
/// workspace, so what has been uploaded is a per-node fact.
fn cache_file_path(root: &Path, node: &str) -> PathBuf {
    let id = worktree_cache_id(root);
    if node.is_empty() {
        cache_dir().join(format!("{id}.json"))
    } else {
        cache_dir().join(format!("{id}-{:016x}.json", stable_hash(node.as_bytes())))
    }
}

/// All watermark files recorded for `root`, one per gateway node (plus the legacy one).
fn cache_file_paths(root: &Path) -> Vec<PathBuf> {
    let id = worktree_cache_id(root);
    let dir = cache_dir();
    let mut paths = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.ends_with(".json")
                && (name == format!("{id}.json") || name.starts_with(&format!("{id}-")))
            {
                paths.push(entry.path());
            }
        }
    }
    paths
}

pub fn load_sync_cache(root: &Path) -> SyncCache {
    load_sync_cache_for(root, "")
}

pub fn load_sync_cache_for(root: &Path, node: &str) -> SyncCache {
    let path = cache_file_path(root, node);
    if let Ok(data) = std::fs::read(&path)
        && let Ok(cache) = serde_json::from_slice::<SyncCache>(&data)
    {
        return cache;
    }
    SyncCache::default()
}

pub fn save_sync_cache(root: &Path, cache: &SyncCache) {
    save_sync_cache_for(root, "", cache)
}

pub fn save_sync_cache_for(root: &Path, node: &str, cache: &SyncCache) {
    let path = cache_file_path(root, node);
    if let Ok(data) = serde_json::to_vec(cache) {
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        if std::fs::write(&temporary, data).is_ok() {
            let _ = std::fs::rename(temporary, path);
        }
    }
}

pub(crate) static PROBED_NODES: std::sync::LazyLock<std::sync::Mutex<HashSet<(PathBuf, String)>>> =
    std::sync::LazyLock::new(Default::default);

/// One upload lock per (checkout, node).
type SyncLocks =
    std::collections::HashMap<(PathBuf, String), std::sync::Arc<tokio::sync::Mutex<()>>>;

static SYNC_LOCKS: std::sync::LazyLock<std::sync::Mutex<SyncLocks>> =
    std::sync::LazyLock::new(Default::default);

pub(crate) fn workspace_sync_lock(
    root: &Path,
    node: &str,
) -> std::sync::Arc<tokio::sync::Mutex<()>> {
    let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    SYNC_LOCKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry((canonical, node.to_string()))
        .or_insert_with(|| std::sync::Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

/// Forgets the watermarks of `root` for every node.
pub fn clear_sync_cache(root: &Path) {
    let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    PROBED_NODES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|(r, _)| r != &canonical);
    crate::call_tree::clear_call_hierarchy_cache_for(root);
    for path in cache_file_paths(root) {
        let _ = std::fs::remove_file(path);
    }
}

/// Forgets the watermark of `root` for one node only.
pub fn clear_sync_cache_for(root: &Path, node: &str) {
    let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    PROBED_NODES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&(canonical, node.to_string()));
    crate::call_tree::clear_call_hierarchy_cache_for(root);
    let _ = std::fs::remove_file(cache_file_path(root, node));
}

/// Drops `rel_paths` from every node's watermark of `root`, so the next sync to any node
/// uploads them again. Used after the client rewrote files itself (refactorings), which no
/// gateway has seen.
pub fn forget_synced_files(root: &Path, rel_paths: &[String]) {
    crate::call_tree::clear_call_hierarchy_cache_for(root);
    for path in cache_file_paths(root) {
        let Ok(data) = std::fs::read(&path) else {
            continue;
        };
        let Ok(mut cache) = serde_json::from_slice::<SyncCache>(&data) else {
            continue;
        };
        let mut changed = false;
        for rel in rel_paths {
            changed |= cache.files.remove(rel).is_some();
        }
        if changed && let Ok(bytes) = serde_json::to_vec(&cache) {
            let _ = std::fs::write(&path, bytes);
        }
    }
}

/// Drops `rel_paths` from the watermark of `root` for gateway `node` and marks them to be sent
/// by the next sync to that node whatever git says about them: the gateway reported them stale,
/// gone from its copy of the workspace (#262).
pub fn resend_lost_files(root: &Path, node: &str, rel_paths: &[String]) {
    if rel_paths.is_empty() {
        return;
    }
    let canonical_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut cache = load_sync_cache_for(&canonical_root, node);
    for rel in rel_paths {
        let path = Path::new(rel);
        if path.is_absolute()
            || path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            continue; // never let the server name a file outside the checkout to upload
        }
        cache.files.remove(rel);
        cache.resend.insert(rel.clone());
    }
    save_sync_cache_for(&canonical_root, node, &cache);
}
