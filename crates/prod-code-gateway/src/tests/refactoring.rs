/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::super::*;
use prod_code_engine_rust::{FileMove, RefactorOutcome, RewrittenFile};

/// A refactoring's rewrites are read at the paths the files had before it, and LSP applies
/// `documentChanges` in order, so they go out before the moves. Sent after them, the rewrite
/// of `a.rs` would land on the file `c.rs` was just moved to. Applied by the client, a module
/// rename (`foo.rs` and `foo/`, with a file created inside it) lands whole.
#[test]
fn a_refactoring_is_serialized_with_its_rewrites_before_its_moves() {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let write = |rel: &str, text: &str| {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("src/lib.rs", "mod foo;\nmod a;\nmod c;\n");
    write("src/foo.rs", "mod inner;\npub use inner::f;\n");
    write("src/foo/inner.rs", "pub fn f() -> u8 { crate::foo::X }\n");
    write("src/a.rs", "pub const A: u8 = 1;\n");
    write("src/c.rs", "pub const C: u8 = 3;\n");
    let rewrite = |rel: &str, new_text: &str| RewrittenFile {
        path: root.join(rel),
        new_text: new_text.to_string(),
        edits: 1,
        old_line_count: std::fs::read_to_string(root.join(rel))
            .unwrap()
            .lines()
            .count() as u32,
    };
    let moved = |from: &str, to: &str| FileMove {
        from: root.join(from),
        to: root.join(to),
    };
    let outcome = RefactorOutcome {
        files: vec![
            rewrite("src/lib.rs", "mod bar;\nmod b;\nmod a;\n"),
            rewrite("src/foo.rs", "mod inner;\nmod extra;\npub use inner::f;\n"),
            rewrite("src/foo/inner.rs", "pub fn f() -> u8 { crate::bar::X }\n"),
            rewrite("src/a.rs", "pub const B: u8 = 1;\n"),
            rewrite("src/c.rs", "pub const A: u8 = 3;\n"),
        ],
        created: vec![RewrittenFile {
            path: root.join("src/foo/extra.rs"),
            new_text: "pub fn extra() {}\n".to_string(),
            edits: 1,
            old_line_count: 0,
        }],
        moves: vec![
            moved("src/foo.rs", "src/bar.rs"),
            moved("src/foo", "src/bar"),
            moved("src/a.rs", "src/b.rs"),
            moved("src/c.rs", "src/a.rs"),
        ],
    };
    let edit = super::super::workspace_edit_json(&outcome);
    let kinds: Vec<&str> = edit["documentChanges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| change["kind"].as_str().unwrap_or("edit"))
        .collect();
    assert_eq!(
        kinds,
        [
            "create", "edit", "edit", "edit", "edit", "edit", "edit", "rename", "rename", "rename",
            "rename"
        ]
    );
    prod_code_mcp::refactor::apply_workspace_edit(&root, &edit).unwrap();
    let read = |rel: &str| std::fs::read_to_string(root.join(rel)).ok();
    assert_eq!(
        read("src/lib.rs").as_deref(),
        Some("mod bar;\nmod b;\nmod a;\n")
    );
    assert_eq!(
        read("src/bar.rs").as_deref(),
        Some("mod inner;\nmod extra;\npub use inner::f;\n")
    );
    assert_eq!(
        read("src/bar/inner.rs").as_deref(),
        Some("pub fn f() -> u8 { crate::bar::X }\n")
    );
    assert_eq!(
        read("src/bar/extra.rs").as_deref(),
        Some("pub fn extra() {}\n")
    );
    assert_eq!(read("src/b.rs").as_deref(), Some("pub const B: u8 = 1;\n"));
    assert_eq!(read("src/a.rs").as_deref(), Some("pub const A: u8 = 3;\n"));
    for gone in ["src/foo.rs", "src/foo", "src/c.rs"] {
        assert!(!root.join(gone).exists(), "{gone} was moved away");
    }
    prod_code_mcp::sync::clear_sync_cache(&root);
}

#[tokio::test]
async fn a_module_rename_by_the_analyzer_lands_whole_in_the_checkout() {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let write = |rel: &str, text: &str| {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(
        "src/lib.rs",
        "pub mod foo;\npub fn g() -> u8 { foo::inner::f() }\n",
    );
    write("src/foo.rs", "pub mod inner;\npub const X: u8 = 1;\n");
    write("src/foo/inner.rs", "pub fn f() -> u8 { crate::foo::X }\n");
    let edit = rename(&root, 0, 8, "bar").await;
    prod_code_mcp::refactor::apply_workspace_edit(&root, &edit).unwrap();
    let read = |rel: &str| std::fs::read_to_string(root.join(rel)).ok();
    assert_eq!(
        read("src/lib.rs").as_deref(),
        Some("pub mod bar;\npub fn g() -> u8 { bar::inner::f() }\n")
    );
    assert_eq!(
        read("src/bar.rs").as_deref(),
        Some("pub mod inner;\npub const X: u8 = 1;\n")
    );
    assert_eq!(
        read("src/bar/inner.rs").as_deref(),
        Some("pub fn f() -> u8 { crate::bar::X }\n")
    );
    assert!(!root.join("src/foo.rs").exists() && !root.join("src/foo").exists());
    prod_code_mcp::sync::clear_sync_cache(&root);
}

/// Renaming a test function inside `#[cfg(test)]` succeeds without hanging and lands whole.
#[tokio::test]
async fn a_rust_test_function_rename_lands_in_the_checkout() {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let write = |rel: &str, text: &str| {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(
        "src/lib.rs",
        "#[cfg(test)]\nmod tests {\n    #[test]\n    fn test_initial_metric() {}\n}\n",
    );
    let edit = rename(&root, 3, 7, "test_updated_metric").await;
    prod_code_mcp::refactor::apply_workspace_edit(&root, &edit).unwrap();
    let read = std::fs::read_to_string(root.join("src/lib.rs")).unwrap();
    assert!(read.contains("fn test_updated_metric()"));
    assert!(!read.contains("fn test_initial_metric()"));

    prod_code_mcp::sync::clear_sync_cache(&root);
}

async fn rename(
    root: &std::path::Path,
    line: u32,
    character: u32,
    new_name: &str,
) -> serde_json::Value {
    let manager = Arc::new(WorkspaceManager::new());
    let lease = manager.get_or_load(root, "rust").await.unwrap();
    let engine = lease.generic_engine.as_ref().unwrap();
    let file = root.join("src/lib.rs");
    let uri = url::Url::from_file_path(&file).unwrap().to_string();
    engine.send_session_notification(1,"textDocument/didOpen",serde_json::json!({"textDocument":{
        "uri":uri,"version":1,"languageId":"rust","text":std::fs::read_to_string(file).unwrap()
    }})).await.unwrap();
    let answer = engine.send_request("textDocument/rename",serde_json::json!({
        "textDocument":{"uri":uri},"position":{"line":line,"character":character},"newName":new_name
    })).await.unwrap();
    assert!(answer.get("error").is_none(), "{answer}");
    assert!(engine.is_alive());
    answer["result"].clone()
}
