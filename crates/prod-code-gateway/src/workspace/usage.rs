/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Who uses a workspace copy right now, and the one step that may take a copy away from them.
//!
//! A session (an engine, a nested `engine_subpath` engine, a dedicated editor) and a remote
//! command hold a [`WorkspaceUse`] on their checkout for as long as they run. The pruners take
//! a copy only through [`claim_for_removal`], which checks for users and for a fresh last-used
//! marker under the same lock that entering takes, and moves the copy aside in that same step.
//! A user therefore either enters first and keeps the copy, or finds it gone and resyncs a
//! fresh one; no deletion runs on a copy someone entered after it was chosen (#1524).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard};

use super::prune::touch_last_used;

/// The prefix of a copy moved aside for deletion; hidden, so no pruner or sync takes it for a
/// workspace.
pub(crate) const TOMBSTONE_PREFIX: &str = ".prod-code-pruning-";

static USERS: LazyLock<Mutex<HashMap<PathBuf, usize>>> = LazyLock::new(Default::default);

fn users() -> MutexGuard<'static, HashMap<PathBuf, usize>> {
    USERS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A use of the workspace copy at a path, from [`WorkspaceUse::enter`] until it drops.
pub struct WorkspaceUse {
    path: PathBuf,
}

impl WorkspaceUse {
    /// Keeps `path` from being taken away without recording a use of it: for work on a copy that
    /// may not be complete yet, or that is only read.
    pub(crate) fn hold(path: &Path) -> Self {
        *users().entry(path.to_path_buf()).or_default() += 1;
        Self {
            path: path.to_path_buf(),
        }
    }

    /// Marks `path` used and records the use on its last-used marker, both under the lock
    /// [`claim_for_removal`] takes. A copy that was already moved aside stays gone: the caller
    /// checks for the directory after entering.
    pub fn enter(path: &Path) -> Self {
        let mut users = users();
        *users.entry(path.to_path_buf()).or_default() += 1;
        touch_last_used(path);
        Self {
            path: path.to_path_buf(),
        }
    }
}

impl Drop for WorkspaceUse {
    fn drop(&mut self) {
        let mut users = users();
        if let Some(count) = users.get_mut(&self.path) {
            *count -= 1;
            if *count == 0 {
                users.remove(&self.path);
            }
        }
    }
}

/// Whether anyone uses `path` or a directory below it.
pub fn in_use_under(path: &Path) -> bool {
    users().keys().any(|used| used.starts_with(path))
}

/// Moves `path` aside for deletion when nobody uses it or anything below it and `still_idle`
/// holds for it, and returns where it went. The check and the rename happen under the lock
/// [`WorkspaceUse::enter`] takes. The caller deletes the returned directory.
pub(crate) fn claim_for_removal(
    path: &Path,
    still_idle: impl FnOnce(&Path) -> bool,
) -> Option<PathBuf> {
    let users = users();
    if users.keys().any(|used| used.starts_with(path)) || !still_idle(path) {
        return None;
    }
    let name = path.file_name()?.to_string_lossy();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let tombstone = path.with_file_name(format!("{TOMBSTONE_PREFIX}{name}-{nanos}"));
    std::fs::rename(path, &tombstone).ok()?;
    drop(users);
    Some(tombstone)
}

/// Runs `f` while no copy is being claimed for removal or entered: a change to a copy made here
/// either comes before a claim's checks or after its rename, never between them.
pub(crate) fn while_claims_wait<R>(f: impl FnOnce() -> R) -> R {
    let _users = users();
    f()
}

/// Retry a detached copy with read-only build caches. Only directories need
/// write permission to unlink children. Files can be hard links into a shared
/// cache, so their permissions must stay unchanged.
pub(crate) fn remove_tombstone(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            use rustix::fs::{Mode, OFlags, open};

            let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW;
            let root = open(path, flags, Mode::empty())?;
            make_cache_dirs_writable(&root, 0)?;
            std::fs::remove_dir_all(path)
        }
        result => result,
    }
}

fn make_cache_dirs_writable(dir: &std::os::fd::OwnedFd, depth: usize) -> std::io::Result<()> {
    use rustix::fs::{Dir, FileType, Mode, OFlags, fchmod, fstat, openat};
    use rustix::io::Errno;

    if depth >= 128 {
        return Err(std::io::Error::other("cache directory nesting limit"));
    }
    let stat = fstat(dir)?;
    let mode = Mode::from_raw_mode(stat.st_mode);
    if stat.st_uid == rustix::process::geteuid().as_raw() && !mode.contains(Mode::WUSR) {
        fchmod(dir, mode | Mode::WUSR)?;
    }
    for entry in Dir::read_from(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if matches!(name.to_bytes(), b"." | b"..")
            || !matches!(entry.file_type(), FileType::Directory | FileType::Unknown)
        {
            continue;
        }
        // Resolve one component at a time against the open parent. A link
        // swapped in after readdir must never redirect the permission change.
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW;
        match openat(dir, name, flags, Mode::empty()) {
            Ok(child) => make_cache_dirs_writable(&child, depth + 1)?,
            Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

/// Deletes the copies an earlier prune moved aside but did not finish deleting.
pub(crate) fn remove_leftover_tombstones(storage_root: &Path) {
    let Ok(entries) = std::fs::read_dir(storage_root) else {
        return;
    };
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(TOMBSTONE_PREFIX)
            && entry.file_type().is_ok_and(|t| t.is_dir())
            && let Err(error) = remove_tombstone(&entry.path())
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%error, path = %entry.path().display(), "failed to remove a retired workspace");
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn pruning_readonly_cache_preserves_external_files_and_directories() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let outside = root.join("live");
        let copy = root.join("project");
        let cache = copy.join("target/cache/nested");
        fs::create_dir_all(&cache).unwrap();
        fs::create_dir(&outside).unwrap();
        let file = outside.join("keep");
        fs::write(&file, "original").unwrap();
        fs::hard_link(&file, cache.join("shared")).unwrap();
        symlink(&outside, cache.join("link")).unwrap();
        symlink(&outside, root.join(".prod-code-pruning-link-1")).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
        for dir in [&cache, cache.parent().unwrap(), &outside] {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o555)).unwrap();
        }
        let retired = claim_for_removal(&copy, |_| true).unwrap();
        remove_leftover_tombstones(root);
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let outside_mode = mode(&outside);
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(outside_mode, 0o555);
        assert_eq!(mode(&file), 0o444);
        assert_eq!(fs::read_to_string(file).unwrap(), "original");
        assert!(!retired.exists(), "detached read-only cache survived");
    }
}
