/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Remember the last successful sync identity. A removed worktree no longer has
//! the .git file that tells us the name of its origin checkout.

use super::cache::{path_hash, worktree_cache_id};
use super::types::WorkspaceIdentity;
use std::path::{Path, PathBuf};

fn receipt(root: &Path) -> Option<PathBuf> {
    // A shared temporary cache is not authoritative for deletion.
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let dir = home.join(".local/share/prod_code/sync");
    Some(dir.join(format!("{}.worktree", worktree_cache_id(root))))
}

pub(super) fn remember(root: &Path, identity: &WorkspaceIdentity) {
    let Some(path) = receipt(root) else {
        return;
    };
    if identity.base.is_none() {
        let _ = std::fs::remove_file(path);
        return;
    }
    let Ok(canonical) = root.canonicalize() else {
        return;
    };
    let Ok(data) = serde_json::to_vec(&(canonical, &identity.name)) else {
        return;
    };
    if std::fs::read(&path).is_ok_and(|old| old == data) {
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

pub(crate) fn remembered(canonical: &Path) -> Option<String> {
    let data = std::fs::read(receipt(canonical)?).ok()?;
    let (path, key): (PathBuf, String) = serde_json::from_slice(&data).ok()?;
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
    std::fs::remove_dir(&root).unwrap();
    assert_eq!(resolve_key(&target, temp.path()).unwrap(), plain.name);
    super::cache::clear_sync_cache(&root);
}
