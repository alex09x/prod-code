/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Which linked worktree inside a checkout a path belongs to (#2402).

use std::path::{Path, PathBuf};

/// The Git directory the checkout at `dir` shares with its worktrees, and whether `dir` is a
/// linked worktree itself. `None` when `dir` holds no readable `.git`.
fn shared_git_dir(dir: &Path) -> Option<(PathBuf, bool)> {
    let dot_git = dir.join(".git");
    if dot_git.is_dir() {
        return Some((std::fs::canonicalize(dot_git).ok()?, false));
    }
    let text = std::fs::read_to_string(&dot_git).ok()?;
    let named = text.lines().find_map(|line| line.strip_prefix("gitdir:"))?;
    let git_dir = dir.join(named.trim());
    // Git writes `commondir` for a linked worktree. The Git directory of a submodule has none.
    match std::fs::read_to_string(git_dir.join("commondir")) {
        Ok(common) => Some((
            std::fs::canonicalize(git_dir.join(common.trim())).ok()?,
            true,
        )),
        Err(_) => Some((std::fs::canonicalize(git_dir).ok()?, false)),
    }
}

/// The linked worktree below `root` that holds `path`, when it belongs to the same repository
/// as `root`. The checkout at `root` is sent to a node without its nested worktrees, so its
/// analyzer has no answer for their files.
///
/// `None` for a path of `root` itself, one outside it or one that does not exist, and for a
/// submodule, a separate clone or a worktree of another repository.
pub fn nested_worktree(root: &Path, path: &Path) -> Option<PathBuf> {
    let root = std::fs::canonicalize(root).ok()?;
    let path = std::fs::canonicalize(path).ok()?;
    let checkout = path
        .ancestors()
        .take_while(|dir| dir.starts_with(&root) && *dir != root)
        .find(|dir| dir.join(".git").symlink_metadata().is_ok())?;
    let (shared, true) = shared_git_dir(checkout)? else {
        return None;
    };
    let opened = root
        .ancestors()
        .find(|dir| dir.join(".git").symlink_metadata().is_ok())?;
    (shared_git_dir(opened)?.0 == shared).then(|| checkout.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::nested_worktree;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "protocol.file.allow=always",
            ])
            .args(args)
            .output()
            .expect("git starts");
        assert!(output.status.success(), "git {args:?}: {output:?}");
    }

    fn repository(dir: &Path) -> PathBuf {
        std::fs::create_dir_all(dir.join("packages/one/src")).unwrap();
        std::fs::write(dir.join("packages/one/package.json"), "{}\n").unwrap();
        std::fs::write(dir.join("packages/one/src/a.ts"), "export {};\n").unwrap();
        git(dir, &["init", "-q"]);
        git(dir, &["add", "."]);
        git(dir, &["commit", "-qm", "base"]);
        std::fs::canonicalize(dir).unwrap()
    }

    fn worktree(root: &Path, at: &Path) -> PathBuf {
        let at = at.to_str().unwrap();
        git(root, &["worktree", "add", "-q", "--detach", at]);
        std::fs::canonicalize(at).unwrap()
    }

    const FILE: &str = "packages/one/src/a.ts";

    #[test]
    fn the_nearest_linked_worktree_owns_its_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = repository(&temp.path().join("main"));
        let inner = worktree(&root, &root.join(".worktrees/task"));
        let deeper = worktree(&inner, &inner.join("again"));

        assert_eq!(
            nested_worktree(&root, &inner.join(FILE)),
            Some(inner.clone())
        );
        assert_eq!(nested_worktree(&root, &inner), Some(inner.clone()));
        assert_eq!(
            nested_worktree(&root, &deeper.join(FILE)),
            Some(deeper.clone())
        );
        assert_eq!(nested_worktree(&inner, &deeper.join(FILE)), Some(deeper));
        assert_eq!(nested_worktree(&inner, &inner.join(FILE)), None);
        // A server opened in a package of the repository, with the worktree inside it.
        let package = root.join("packages/one");
        let local = worktree(&root, &package.join("wt"));
        assert_eq!(nested_worktree(&package, &local.join(FILE)), Some(local));
    }

    #[test]
    fn paths_of_the_opened_checkout_and_outside_it_are_not_nested() {
        let temp = tempfile::tempdir().unwrap();
        let root = repository(&temp.path().join("main"));
        let beside = worktree(&root, &temp.path().join("beside"));

        assert_eq!(nested_worktree(&root, &root.join(FILE)), None);
        assert_eq!(nested_worktree(&root, &root), None);
        assert_eq!(nested_worktree(&root, &beside.join(FILE)), None);
        assert_eq!(nested_worktree(&root, &root.join("missing.ts")), None);
    }

    #[test]
    fn submodules_clones_and_other_repositories_worktrees_are_left_alone() {
        let temp = tempfile::tempdir().unwrap();
        let root = repository(&temp.path().join("main"));
        let other = repository(&temp.path().join("other"));
        let source = other.to_str().unwrap();
        git(&root, &["submodule", "--quiet", "add", source, "sub"]);
        git(&root, &["clone", "-q", source, "clone"]);
        let foreign = worktree(&other, &root.join("foreign"));
        std::fs::create_dir_all(root.join("broken")).unwrap();
        std::fs::write(root.join("broken/.git"), "gitdir: /nonexistent\n").unwrap();
        std::fs::write(root.join("broken/a.ts"), "export {};\n").unwrap();

        for path in [
            root.join("sub").join(FILE),
            root.join("clone").join(FILE),
            foreign.join(FILE),
            root.join("broken/a.ts"),
        ] {
            assert_eq!(nested_worktree(&root, &path), None, "{}", path.display());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_belongs_to_the_checkout_that_holds_the_file() {
        let temp = tempfile::tempdir().unwrap();
        let root = repository(&temp.path().join("main"));
        let inner = worktree(&root, &root.join("task"));
        std::os::unix::fs::symlink(inner.join("packages"), root.join("into")).unwrap();
        std::os::unix::fs::symlink(root.join("packages"), inner.join("out")).unwrap();

        assert_eq!(
            nested_worktree(&root, &root.join("into/one/src/a.ts")),
            Some(inner.clone())
        );
        assert_eq!(
            nested_worktree(&root, &inner.join("out/one/src/a.ts")),
            None
        );
    }
}
