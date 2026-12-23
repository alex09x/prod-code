/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A file of a worktree that lies inside the opened checkout is asked about in that worktree
//! (#2402).

use super::fixture::{PRIMARY_LIB, SIBLING_LIB, dual_worktree_gateway};
use super::*;
use std::path::{Path, PathBuf};

const CANARY: &str = "sibling-worktree-canary";

fn opened_checkout() -> (Workspace, PathBuf) {
    let ws = rust_workspace(PRIMARY_LIB);
    commit(&ws);
    let root = std::fs::canonicalize(ws.root()).expect("canonicalize the checkout");
    (ws, root)
}

/// A worktree at `relative` inside `root` whose uncommitted `src/lib.rs` names `canary`.
fn nested_worktree(root: &Path, relative: &str, canary: &str) -> PathBuf {
    let path = root.join(relative);
    git(
        root,
        &["worktree", "add", "--detach", path.to_str().unwrap()],
    );
    std::fs::write(path.join("src/lib.rs"), SIBLING_LIB.replace(CANARY, canary))
        .expect("write the worktree's lib.rs");
    path
}

async fn answer(remote: SocketAddr, root: &Path, tool: &str, args: serde_json::Value) -> String {
    let result = execute_tool(remote, root, tool, args.clone())
        .await
        .unwrap_or_else(|e| panic!("{tool} {args}: {e:#}"));
    let text = text_of(&result);
    assert!(!result.is_error, "{tool} {args}: {text}");
    text
}

/// Every position tool, for the three usual places of such a worktree, by absolute path and by
/// the path relative to the opened checkout.
#[tokio::test]
async fn a_path_in_a_nested_worktree_is_answered_by_that_worktree() {
    let (_ws, root) = opened_checkout();
    for place in ["A", ".worktrees/E", ".claude/worktrees/D"] {
        let tree = nested_worktree(&root, place, CANARY);
        let (remote, seen) = dual_worktree_gateway(root.clone()).await;
        for path in [
            tree.join("src/lib.rs").to_string_lossy().into_owned(),
            format!("{place}/src/lib.rs"),
        ] {
            for (tool, line, column, own) in [
                ("code_definition", 5, 8, "helper_sibling"),
                ("code_references", 5, 8, "caller_sibling"),
                ("code_callers", 5, 8, "caller_sibling"),
                ("code_callees", 5, 8, "helper_sibling"),
                ("code_hover", 5, 8, "SiblingReturn"),
                ("code_type_at", 5, 8, "SiblingReturn"),
                ("code_implementations", 2, 11, "SiblingImpl"),
                ("code_supertypes", 2, 11, "SiblingSuper"),
            ] {
                let args = serde_json::json!({ "path": path, "line": line, "character": column });
                let text = answer(remote, &root, tool, args).await;
                assert!(text.contains(own), "{tool} {path}: {text}");
                assert!(!text.to_lowercase().contains("primary"), "{tool}: {text}");
                let elsewhere = text
                    .split("file://")
                    .skip(1)
                    .find(|uri| !uri.starts_with(tree.to_str().unwrap()));
                assert_eq!(elsewhere, None, "{tool} {path}: {text}");
            }
            let args = serde_json::json!({ "query": "helper_", "path": path });
            let text = answer(remote, &root, "code_symbols", args).await;
            assert!(text.contains("helper_sibling"), "{path}: {text}");
            assert!(!text.contains("helper_primary"), "{path}: {text}");
        }
        let seen = seen.lock().unwrap().clone();
        let tree = tree.to_string_lossy();
        assert!(
            !seen.is_empty() && seen.iter().all(|r| *r == tree),
            "only the worktree itself is sent to the node: {seen:?}"
        );
    }
}

/// Two worktrees with different uncommitted text at one relative path, asked about in turn, in
/// the other order and at the same time: each answer comes from the worktree the path names.
#[tokio::test]
async fn two_nested_worktrees_never_answer_for_each_other() {
    let (_ws, root) = opened_checkout();
    for name in ["A", "B"] {
        nested_worktree(&root, name, &format!("canary-of-{name}"));
    }
    let (remote, _) = dual_worktree_gateway(root.clone()).await;
    let ask = async |name: &str, other: &str| {
        let args = serde_json::json!({
            "path": format!("{name}/src/lib.rs"), "line": 15, "character": 8
        });
        let text = answer(remote, &root, "code_definition", args).await;
        assert!(text.contains(&format!("canary-of-{name}")), "{text}");
        assert!(!text.contains(&format!("canary-of-{other}")), "{text}");
        let args = serde_json::json!({
            "path": format!("{name}/src/lib.rs"), "line": 5, "character": 8
        });
        let text = answer(remote, &root, "code_references", args).await;
        assert!(text.contains(&format!("/{name}/src/lib.rs")), "{text}");
        assert!(!text.contains(&format!("/{other}/src/lib.rs")), "{text}");
    };
    for _ in 0..3 {
        ask("A", "B").await;
        ask("B", "A").await;
        ask("A", "B").await;
        tokio::join!(ask("B", "A"), ask("A", "B"));
    }
}

/// What must stay as it was: a path of the opened checkout, a server opened in the worktree
/// itself, and an explicit `workspace`, which a path of another worktree still contradicts.
#[tokio::test]
async fn other_selections_stay_as_they_were() {
    let (_ws, root) = opened_checkout();
    let tree = nested_worktree(&root, ".worktrees/E", CANARY);
    let (remote, _) = dual_worktree_gateway(root.clone()).await;
    let at = |path: &str| serde_json::json!({ "path": path, "line": 5, "character": 8 });

    let own = answer(remote, &root, "code_references", at("src/lib.rs")).await;
    assert!(own.contains("caller_primary"), "{own}");
    let inside = answer(remote, &tree, "code_references", at("src/lib.rs")).await;
    assert!(inside.contains("caller_sibling"), "{inside}");

    let mut chosen = at("src/lib.rs");
    chosen["workspace"] = serde_json::json!(tree);
    let chosen = answer(remote, &root, "code_references", chosen).await;
    assert!(chosen.contains("caller_sibling"), "{chosen}");

    let mut contradiction = at(".worktrees/E/src/lib.rs");
    contradiction["workspace"] = serde_json::json!(root);
    let error = execute_tool(nowhere(), &root, "code_references", contradiction)
        .await
        .expect_err("an explicit workspace is not widened to a worktree inside it");
    assert!(
        format!("{error:#}").contains("nested Git worktree"),
        "{error:#}"
    );
}
