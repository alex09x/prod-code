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

/// The parts of a cargo target directory that a new worktree's copy takes from the main copy
/// when it is seeded: compiled crates, build-script outputs and cargo's fingerprints. A registry
/// crate has the same source path in every copy, so its fingerprint still matches and it is not
/// compiled again; only the workspace's own crates are (#278: 8 crates in 37.0 s against 305 in
/// 106.2 s). Incremental caches belong to those crates and are left behind. The copy is the
/// worktree's own: nothing is shared afterwards, so no build waits on another's lock.
pub(crate) const SEEDED_BUILD_DIRS: &[&str] = &["deps", "build", ".fingerprint"];

/// Free and total bytes of a filesystem.
#[derive(Debug, Clone, Copy)]
pub struct DiskSpace {
    pub free: u64,
    pub total: u64,
}

/// The share of its filesystem a seed must leave free (#419): above the janitor's 15% prune
/// line (#386), so seeding a worktree never pushes the node into pruning or into the disk
/// pressure that placement avoids (#396).
pub(crate) const SEED_MIN_FREE_SHARE: f64 = 0.20;

/// Whether copying `size` bytes of `what` fits in `space`: twice the size free, and a fifth of
/// the filesystem still free afterwards. A copy that does not fit is logged as skipped: the
/// worktree's first build or install is then slower, not broken (#419).
pub fn seed_fits(what: &str, size: u64, space: Option<DiskSpace>) -> bool {
    let Some(space) = space else {
        return false;
    };
    let after = space.free.saturating_sub(size);
    let fits = space.free >= size.saturating_mul(2)
        && after as f64 >= SEED_MIN_FREE_SHARE * space.total as f64;
    if !fits {
        let mb = |bytes: u64| bytes / (1024 * 1024);
        tracing::info!(
            what,
            size_mb = mb(size),
            free_mb = mb(space.free),
            total_mb = mb(space.total),
            "🌱 [SEED] skipped: the copy would leave too little disk free"
        );
    }
    fits
}

/// Bytes that seed copies were admitted for and are still writing, across every target: each
/// copy is checked against the free space less these, so concurrent copies into different
/// worktrees cannot together go below the floor that each passes alone (#1527).
#[derive(Default)]
pub(crate) struct SeedLedger(std::sync::Mutex<u64>);

/// The ledger of the gateway's seed copies. Tests pass their own: bytes a test held in this one
/// shrank the free space of another test running beside it.
pub(crate) static SEEDS_IN_FLIGHT: SeedLedger = SeedLedger(std::sync::Mutex::new(0));

/// Where a seed reads its filesystem's free space: a snapshot (tests), or a probe read only
/// once the copy holds the in-flight ledger, so it sees every copy that finished before it.
pub(crate) trait SpaceProbe {
    fn read(self) -> Option<DiskSpace>;
}

impl SpaceProbe for Option<DiskSpace> {
    fn read(self) -> Option<DiskSpace> {
        self
    }
}

impl<F: FnOnce() -> Option<DiskSpace>> SpaceProbe for F {
    fn read(self) -> Option<DiskSpace> {
        self()
    }
}

/// Disk held for one admitted seed copy until it is dropped, when the copy has finished.
#[must_use]
pub(crate) struct SeedReservation<'a>(&'a SeedLedger, u64);

impl Drop for SeedReservation<'_> {
    fn drop(&mut self) {
        let mut held = self.0.0.lock().unwrap_or_else(|e| e.into_inner());
        *held = held.saturating_sub(self.1);
    }
}

/// Admits a copy of `size` bytes of `what` when it fits (`seed_fits`) in the space `probe`
/// reads less what other seed copies in `ledger` still hold, and holds the bytes until the
/// reservation is dropped. The probe and the check run under the ledger's lock, never the copy.
pub(crate) fn reserve_seed<'a>(
    ledger: &'a SeedLedger,
    what: &str,
    size: u64,
    probe: impl SpaceProbe,
) -> Option<SeedReservation<'a>> {
    let mut held = ledger.0.lock().unwrap_or_else(|e| e.into_inner());
    let space = probe.read().map(|space| DiskSpace {
        free: space.free.saturating_sub(*held),
        total: space.total,
    });
    if !seed_fits(what, size, space) {
        return None;
    }
    *held = held.saturating_add(size);
    Some(SeedReservation(ledger, size))
}

/// Copies the seed copy's `target/debug` build cache into the new copy at `to`, when there is
/// one and it fits (`seed_fits`). Returns the bytes copied, or `None` when there was nothing to
/// copy or no room for it.
pub fn seed_build_cache(
    from: &std::path::Path,
    to: &std::path::Path,
) -> std::io::Result<Option<u64>> {
    seed_build_cache_within(from, to, &SEEDS_IN_FLIGHT, || disk_space(to))
}

pub(crate) fn seed_build_cache_within(
    from: &std::path::Path,
    to: &std::path::Path,
    ledger: &SeedLedger,
    space: impl SpaceProbe,
) -> std::io::Result<Option<u64>> {
    let source = from.join("target").join("debug");
    let parts: Vec<&str> = SEEDED_BUILD_DIRS
        .iter()
        .copied()
        .filter(|part| source.join(part).is_dir())
        .collect();
    if parts.is_empty() {
        return Ok(None);
    }
    let size: u64 = parts.iter().map(|part| tree_size(&source.join(part))).sum();
    let Some(_reservation) = reserve_seed(ledger, "target/debug", size, space) else {
        return Ok(None);
    };
    let dest = to.join("target").join("debug");
    std::fs::create_dir_all(&dest)?;
    for part in parts {
        // `cp -a` keeps modification times: cargo compares a crate's outputs with those of the
        // crates it depends on, and fresh times in copy order would make half of them stale.
        let status = std::process::Command::new("cp")
            .arg("-a")
            .arg(source.join(part))
            .arg(&dest)
            .status();
        if !status.as_ref().is_ok_and(|status| status.success()) {
            // Half a part would pass for a seeded cache whose fingerprints no longer match
            // what is on disk (#1525).
            let _ = std::fs::remove_dir_all(dest.join(part));
            let status = status?;
            return Err(std::io::Error::other(format!(
                "copying {} failed: {status}",
                source.join(part).display()
            )));
        }
    }
    Ok(Some(size))
}

/// Bytes of every regular file under `dir`.
pub fn tree_size(dir: &std::path::Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => tree_size(&entry.path()),
            Ok(kind) if kind.is_file() => entry.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .sum()
}

/// Free and total bytes of the filesystem that holds `path` (or its nearest existing parent).
pub fn disk_space(path: &std::path::Path) -> Option<DiskSpace> {
    use std::os::unix::ffi::OsStrExt;
    let existing = path.ancestors().find(|p| p.exists())?;
    let c_path = std::ffi::CString::new(existing.as_os_str().as_bytes()).ok()?;
    // SAFETY: an all-zero `statvfs` is a valid value for the call to fill in.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c_path` is a valid NUL-terminated path and `stat` is valid for writes.
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    // The fields are `u64` on Linux and narrower on macOS.
    #[allow(clippy::unnecessary_cast)]
    let (free, total) = (
        stat.f_bavail as u64 * stat.f_frsize as u64,
        stat.f_blocks as u64 * stat.f_frsize as u64,
    );
    Some(DiskSpace { free, total })
}

/// Copies the sources of the seed copy `src` into the new copy `dst`: every per-node cache
/// (`is_node_cache`) stays behind. Some of them hold the seed copy's absolute paths. A CMake
/// `build/` made the new worktree's `check` fail on the old `CMakeCache.txt`, and its
/// `compile_commands.json` pointed clangd at the other copy's sources (#416). The caches that are
/// safe to move are seeded on purpose: `seed_build_cache` and `seed_dependency_trees`.
pub fn copy_tree(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<usize> {
    copy_tree_with_root(src, src, dst)
}

fn copy_tree_with_root(
    workspace_root: &std::path::Path,
    src: &std::path::Path,
    dst: &std::path::Path,
) -> std::io::Result<usize> {
    let mut copied = 0;
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        if is_node_cache(&name.to_string_lossy()) {
            continue;
        }
        let from = entry.path();
        let to = dst.join(&name);
        if entry.file_type()?.is_symlink() {
            // Keep tracked links as links, including links whose generated target is not present
            // yet (#1889). Only copy links whose target stays in the seed tree.
            let target = std::fs::read_link(&from)?;
            if symlink_target_stays_in_tree(workspace_root, &from, &target) {
                std::os::unix::fs::symlink(target, &to)?;
                copied += 1;
            }
        } else if from.is_dir() {
            // A virtual environment is copied whole, its symlinks kept, by
            // `seed_dependency_trees`.
            if !is_virtualenv(&from) {
                copied += copy_tree_with_root(workspace_root, &from, &to)?;
            }
        } else if from.is_file() {
            std::fs::copy(&from, &to)?;
            copied += 1;
        }
    }
    Ok(copied)
}

pub(crate) fn symlink_target_stays_in_tree(
    root: &std::path::Path,
    link: &std::path::Path,
    target: &std::path::Path,
) -> bool {
    use std::path::Component;

    if target.is_absolute() {
        return false;
    }
    let Ok(root) = std::fs::canonicalize(root) else {
        return false;
    };
    let Some(parent) = link
        .parent()
        .and_then(|parent| std::fs::canonicalize(parent).ok())
        .and_then(|parent| {
            parent
                .strip_prefix(&root)
                .ok()
                .map(std::path::Path::to_path_buf)
        })
    else {
        return false;
    };
    let mut components: Vec<std::ffi::OsString> = parent
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name.to_os_string()),
            _ => None,
        })
        .collect();
    for component in target.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(name) => components.push(name.to_os_string()),
            Component::ParentDir => {
                if components.pop().is_none() {
                    return false;
                }
            }
            Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    let mut resolved = root.clone();
    for component in components {
        resolved.push(component);
        match std::fs::symlink_metadata(&resolved) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                let Ok(canonical) = std::fs::canonicalize(&resolved) else {
                    return false;
                };
                if !canonical.starts_with(&root) {
                    return false;
                }
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(_) => return false,
        }
    }
    true
}

/// Build products, dependency trees and virtual environments: per-node caches, not sources. They
/// never travel back to the client, and they are not the client's to delete.
pub fn is_node_cache(name: &str) -> bool {
    matches!(
        name,
        ".git"
            | ".prod"
            | "target"
            | "node_modules"
            | ".venv"
            | "venv"
            | "__pycache__"
            | ".pytest_cache"
            | ".mypy_cache"
            | ".ruff_cache"
            | ".tox"
            | ".nox"
            | "build"
            | ".build"
            | "dist"
            | ".cache"
            | ".next"
            | ".turbo"
            | "coverage"
            | "DerivedData"
            | ".swiftpm"
            | ".gradle"
    ) || name == workspace::LAST_USED_MARKER
        || name == workspace::STALE_MARKER
        || name == workspace::EXEC_CREATED_MARKER
        || name == workspace::PIN_MARKER
}

pub fn walk_files(root: &std::path::Path, dir: &std::path::Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if is_node_cache(&name) {
            continue;
        }
        // A directory symlink is kept as a link (`copy_tree`, #414) and is not walked: its
        // files are reached under their real path or not at all, so reconciliation never
        // deletes a target through an alias, and a link to a parent cannot recurse (#1526).
        if entry.file_type().is_ok_and(|t| t.is_symlink()) && path.is_dir() {
            continue;
        }
        if path.is_dir() {
            walk_files(root, &path, out);
        } else if path.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            let rel = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().to_string())
                .collect::<Vec<_>>()
                .join("/");
            out.push((rel, path));
        }
    }
}
