/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::{select, worktree_note};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn git(dir: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .output()
        .expect("git starts");
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

/// A checkout with two worktrees inside it, `A` and `.worktrees/E`.
fn checkout() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/probe.ts"), "export {};\n").unwrap();
    git(&root, &["init", "-q"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "base"]);
    for place in ["A", ".worktrees/E"] {
        git(&root, &["worktree", "add", "-q", "--detach", place]);
    }
    (temp, root)
}

/// The worktree the call moved to and its arguments afterwards.
fn selected(root: &Path, tool: &str, mut args: Value) -> (Option<PathBuf>, Value) {
    let worktree = select(root, tool, &mut args).unwrap_or_else(|e| panic!("{tool}: {e:#}"));
    (worktree, args)
}

#[test]
fn a_change_names_the_same_file_from_the_worktree() {
    let (_temp, root) = checkout();
    let tree = root.join(".worktrees/E");
    let (worktree, args) = selected(
        &root,
        "code_rename",
        json!({ "path": ".worktrees/E/src/probe.ts", "line": 1, "new_name": "next" }),
    );
    assert_eq!(worktree.as_deref(), Some(tree.as_path()));
    assert_eq!(
        args,
        json!({ "path": "src/probe.ts", "line": 1, "new_name": "next" })
    );

    for (given, inside) in [(".worktrees/E", "."), (".worktrees/E/src", "src")] {
        let (worktree, args) = selected(&root, "code_symbols", json!({ "path": given }));
        assert_eq!(worktree.as_deref(), Some(tree.as_path()), "{given}");
        assert_eq!(args["path"], inside);
    }

    let absolute = tree.join("src/probe.ts");
    for key in ["path", "file_path", "file"] {
        let given = json!({ key: absolute });
        let (worktree, args) = selected(&root, "code_references", given.clone());
        assert_eq!(worktree.as_deref(), Some(tree.as_path()), "{key}");
        assert_eq!(args, given);
    }
}

/// A move writes two files, so both have to be in the worktree the call runs in. The
/// destination usually does not exist yet.
#[test]
fn a_move_stays_in_one_checkout() {
    let (_temp, root) = checkout();
    for tool in ["code_move", "code_move_module"] {
        let (worktree, args) = selected(
            &root,
            tool,
            json!({ "path": "A/src/probe.ts", "to": "A/src/deep/new.ts" }),
        );
        assert_eq!(worktree, Some(root.join("A")), "{tool}");
        assert_eq!(args["to"], "src/deep/new.ts", "{tool}");

        let outside = root.join(".worktrees/E/src/new.ts");
        for to in ["src/new.ts", outside.to_str().unwrap()] {
            let mut args = json!({ "path": "A/src/probe.ts", "to": to });
            let error = select(&root, tool, &mut args).expect_err(to).to_string();
            assert!(error.contains("outside the worktree"), "{tool}: {error}");
            assert!(error.contains(to), "{tool}: {error}");
        }
    }
}

#[test]
fn other_checkouts_named_from_the_opened_one_keep_their_place() {
    let (_temp, root) = checkout();
    let (_, args) = selected(
        &root,
        "code_rename",
        json!({ "path": "A/src/probe.ts", "also_in": ["../app", "/srv/other"] }),
    );
    assert_eq!(args["also_in"][0], json!(root.join("../app")));
    assert_eq!(args["also_in"][1], "/srv/other");
}

#[test]
fn calls_that_do_not_follow_a_path_are_left_alone() {
    let (_temp, root) = checkout();
    for (tool, given) in [
        // The file is the opened checkout's own, or is not there.
        ("code_references", json!({ "path": "src/probe.ts" })),
        ("code_references", json!({ "path": "A/src/none.ts" })),
        // No file at all.
        ("code_symbols", json!({ "query": "probe" })),
        ("code_definition", json!({ "path": " ", "symbol": "probe" })),
        // Several repositories, or a tool that reads the file itself.
        (
            "code_symbols",
            json!({ "path": "A/src/probe.ts", "repos": ["../app"] }),
        ),
        ("code_grep", json!({ "path": "A/src", "pattern": "x" })),
        ("code_outline", json!({ "path": "A/src/probe.ts" })),
    ] {
        let (worktree, args) = selected(&root, tool, given.clone());
        assert_eq!(worktree, None, "{tool} {given}");
        assert_eq!(args, given);
    }
}

#[test]
fn the_note_names_a_worktree_the_caller_did_not_choose() {
    let (_temp, root) = checkout();
    let tree = root.join(".worktrees/E");
    for tool in ["code_references", "code_rename", "code_workflow"] {
        let note = worktree_note(&root, &tree, tool, false).expect(tool);
        assert!(note.contains("Git worktree .worktrees/E,"), "{note}");
    }
    for (selected, tool, chosen) in [
        (&tree, "code_references", true),
        (&root, "code_references", false),
        (&tree, "code_test", false),
    ] {
        assert_eq!(worktree_note(&root, selected, tool, chosen), None, "{tool}");
    }
    let beside = Path::new("/somewhere/else");
    assert_eq!(worktree_note(&root, beside, "code_rename", false), None);
}
