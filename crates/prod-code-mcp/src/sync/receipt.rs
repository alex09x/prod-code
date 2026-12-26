/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Remember the last successful sync identity of each checkout. A removed worktree no longer has
//! the .git file that tells us the name of its origin checkout, and the other records of a sync do
//! not say where their checkout is.

use super::cache::{path_hash, worktree_cache_id};
use super::types::WorkspaceIdentity;
use std::path::{Path, PathBuf};

/// Follows the id of the checkout. Only worktrees had a receipt at first.
pub(crate) const ENDING: &str = ".worktree";

fn receipt(root: &Path) -> Option<PathBuf> {
    // A shared temporary cache is not authoritative for deletion.
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let dir = home.join(".local/share/prod_code/sync");
    Some(dir.join(format!("{}{ENDING}", worktree_cache_id(root))))
}

pub(super) fn remember(root: &Path, identity: &WorkspaceIdentity) {
    let Some(path) = receipt(root) else {
        return;
    };
    let Ok(canonical) = root.canonicalize() else {
        return;
    };
    let Ok(data) = serde_json::to_vec(&(canonical, &identity.name)) else {
        return;
    };
    if std::fs::read(&path).is_ok_and(|old| old == data) {
        // Its time says when the checkout was last used.
        let _ = std::fs::File::options()
            .append(true)
            .open(&path)
            .and_then(|file| file.set_modified(std::time::SystemTime::now()));
        return;
    }
    let tmp = path.with_extension(format!("{}.pending", std::process::id()));
    if let Ok(mut file) = std::fs::File::create_new(&tmp) {
        use std::io::Write;
        if file.write_all(&data).is_ok() && std::fs::rename(&tmp, path).is_ok() {
            return;
        }
        let _ = std::fs::remove_file(tmp);
    }
}

/// The checkout a receipt is of, and the name of its copy.
pub(crate) fn read(receipt: &Path) -> Option<(PathBuf, String)> {
    serde_json::from_slice(&std::fs::read(receipt).ok()?).ok()
}

/// The name of the copy of the worktree that was at `canonical`.
pub(crate) fn remembered(canonical: &Path) -> Option<String> {
    let (path, key) = read(&receipt(canonical)?)?;
    let suffix = format!("--wt-{:08x}", path_hash(canonical));
    (path == canonical && key.ends_with(&suffix) && crate::drop_copy::is_copy_key(&key))
        .then_some(key)
}

#[test]
fn deleted_worktree_keeps_the_synced_origin_name_until_path_reuse() {
    use crate::drop_copy::{DropTarget, resolve_key};
    use crate::sync::workspace_identity;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("topic");
    let origin = temp.path().join("origin/.git/worktrees/topic");
    std::fs::create_dir_all(&origin).unwrap();
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join(".git"), format!("gitdir: {}", origin.display())).unwrap();
    let identity = workspace_identity(&root);
    assert!(identity.name.starts_with("origin--wt-"));
    let target = DropTarget::Path(root.clone());
    super::cache::save_sync_cache(&root, &Default::default());
    remember(&root, &identity);
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(resolve_key(&target, temp.path()).unwrap(), identity.name);
    std::fs::create_dir(&root).unwrap();
    let plain = workspace_identity(&root);
    remember(&root, &plain);
    let file = receipt(&root).unwrap();
    let canonical = root.canonicalize().unwrap();
    std::fs::remove_dir(&root).unwrap();
    assert_eq!(resolve_key(&target, temp.path()).unwrap(), plain.name);
    assert_eq!(read(&file), Some((canonical, plain.name)));
    super::cache::clear_sync_cache(&root);
    std::fs::remove_file(file).unwrap();
}

/// The records go before the receipt does. After that only its time tells the last use.
#[test]
fn every_sync_renews_the_time_of_the_receipt() {
    use std::time::{Duration, SystemTime};
    let temp = tempfile::tempdir().unwrap();
    let identity = crate::sync::workspace_identity(temp.path());
    super::cache::save_sync_cache(temp.path(), &Default::default());
    remember(temp.path(), &identity);
    let file = receipt(temp.path()).unwrap();
    let old = SystemTime::now() - Duration::from_secs(1_000_000);
    std::fs::File::open(&file)
        .unwrap()
        .set_modified(old)
        .unwrap();
    remember(temp.path(), &identity);
    let renewed = file.metadata().unwrap().modified().unwrap();
    assert!(renewed.elapsed().unwrap_or_default() < Duration::from_secs(600));
    super::cache::clear_sync_cache(temp.path());
    std::fs::remove_file(file).unwrap();
}
