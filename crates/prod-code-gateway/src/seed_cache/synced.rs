/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The sources a new worktree copy takes from the copy of its origin checkout.

use std::collections::BTreeSet;
use std::path::Path;

/// Copies into the new worktree copy `dst` only the files the client synced into the seed copy
/// `src` (its sync manifest, `synced`). Files the client never sent are the other checkout's:
/// its ignored `Cargo.lock` or a lock a build on the node wrote. Copied into a worktree that
/// ignores its own lock too, nothing replaced it, and Cargo read the other checkout's crate
/// graph (#2105). An empty manifest (a copy older than sync ownership) copies the whole tree.
pub fn copy_synced_sources(
    src: &Path,
    dst: &Path,
    synced: &BTreeSet<String>,
) -> std::io::Result<usize> {
    if synced.is_empty() {
        return super::copy_tree(src, dst);
    }
    std::fs::create_dir_all(dst)?;
    let mut copied = 0;
    for relative in synced {
        let rel = Path::new(relative);
        if rel.is_absolute()
            || rel
                .components()
                .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            continue;
        }
        let from = src.join(rel);
        let to = dst.join(rel);
        let Ok(meta) = std::fs::symlink_metadata(&from) else {
            continue;
        };
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if meta.file_type().is_symlink() {
            let target = std::fs::read_link(&from)?;
            if super::build_cache::symlink_target_stays_in_tree(src, &from, &target) {
                std::os::unix::fs::symlink(target, &to)?;
                copied += 1;
            }
        } else if meta.is_file() {
            std::fs::copy(&from, &to)?;
            copied += 1;
        }
    }
    Ok(copied)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #2105: the origin copy's ignored `Cargo.lock` and its build outputs stay behind; what the
    /// client synced, links inside the tree included, is copied.
    #[test]
    fn a_new_worktree_copy_takes_only_what_the_client_synced() {
        let dir = tempfile::Builder::new()
            .prefix("seedsrc")
            .tempdir()
            .unwrap();
        let src = dir.path().join("origin");
        let dst = dir.path().join("origin--wt-1");
        std::fs::create_dir_all(src.join("src")).unwrap();
        std::fs::create_dir_all(src.join("benches/compare")).unwrap();
        std::fs::write(src.join("Cargo.toml"), "[package]\nname = \"origin\"\n").unwrap();
        std::fs::write(src.join("src/lib.rs"), "pub fn f() {}\n").unwrap();
        std::fs::write(src.join("Cargo.lock"), "name = \"origin\"\n").unwrap();
        std::fs::write(src.join("benches/compare/Cargo.lock"), "x").unwrap();
        std::os::unix::fs::symlink("lib.rs", src.join("src/alias.rs")).unwrap();
        let synced: BTreeSet<String> = ["Cargo.toml", "src/lib.rs", "src/alias.rs", "src/gone.rs"]
            .into_iter()
            .map(String::from)
            .collect();

        let copied = copy_synced_sources(&src, &dst, &synced).unwrap();

        assert_eq!(copied, 3);
        assert!(dst.join("Cargo.toml").is_file());
        assert!(dst.join("src/lib.rs").is_file());
        assert_eq!(
            std::fs::read_link(dst.join("src/alias.rs")).unwrap(),
            Path::new("lib.rs")
        );
        assert!(
            !dst.join("Cargo.lock").exists(),
            "the origin's ignored lock was copied"
        );
        assert!(!dst.join("benches").exists());
    }

    #[test]
    fn a_copy_without_a_sync_manifest_is_copied_whole() {
        let dir = tempfile::Builder::new()
            .prefix("seedsrc")
            .tempdir()
            .unwrap();
        let src = dir.path().join("origin");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("Cargo.lock"), "x").unwrap();
        let dst = dir.path().join("copy");
        copy_synced_sources(&src, &dst, &BTreeSet::new()).unwrap();
        assert!(dst.join("Cargo.lock").is_file());
    }
}
