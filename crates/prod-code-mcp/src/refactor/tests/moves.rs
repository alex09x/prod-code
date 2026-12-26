/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::helpers::{at, tree, whole};
use crate::refactor::execute::apply_workspace_edit;

/// A batch that moves a whole directory, edits inside it, creates a file in a new directory,
/// deletes a file and a directory tree, and then fails: every path and byte is back, the
/// moved directory at its old name and nothing the batch created left behind.
#[test]
fn a_failure_after_a_directory_move_puts_every_path_and_byte_back() {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    crate::sync::clear_sync_cache(&root);
    std::fs::create_dir_all(root.join("src/foo")).unwrap();
    std::fs::create_dir_all(root.join("src/stale/deep")).unwrap();
    std::fs::write(root.join("src/lib.rs"), "mod foo;\n").unwrap();
    std::fs::write(root.join("src/foo/mod.rs"), "pub mod a;\n").unwrap();
    std::fs::write(root.join("src/foo/a.rs"), "// \u{1F600}\npub fn a() {}\n").unwrap();
    std::fs::write(root.join("src/gone.rs"), "pub fn gone() {}\n").unwrap();
    std::fs::write(root.join("src/stale/deep/x.rs"), "x\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let gone = root.join("src/gone.rs");
        std::fs::set_permissions(&gone, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::write(root.join("blocker"), "not a directory\n").unwrap();
    let before = tree(&root);

    let uri = |rel: &str| format!("file://{}/{}", root.display(), rel);
    let edit = serde_json::json!({ "documentChanges": [
        { "textDocument": { "uri": uri("src/lib.rs"), "version": null }, "edits": whole("mod bar;\n") },
        { "kind": "rename", "oldUri": uri("src/foo"), "newUri": uri("src/bar"), "options": { "overwrite": false } },
        { "textDocument": { "uri": uri("src/bar/a.rs"), "version": null }, "edits": at(1, 7, 8, "b") },
        { "kind": "create", "uri": uri("src/new/fresh.rs") },
        { "textDocument": { "uri": uri("src/new/fresh.rs"), "version": null }, "edits": at(0, 0, 0, "fresh\n") },
        { "kind": "delete", "uri": uri("src/gone.rs") },
        { "kind": "delete", "uri": uri("src/stale"), "options": { "recursive": true } },
        { "textDocument": { "uri": uri("blocker/inner.rs"), "version": null }, "edits": whole("x\n") }
    ]});

    let err = apply_workspace_edit(&root, &edit).expect_err("the last write cannot happen");
    assert!(format!("{err:#}").contains("put back"), "{err:#}");
    assert_eq!(tree(&root), before, "every path and byte is as it was");
    crate::sync::clear_sync_cache(&root);
}

/// The same batch without the failing step lands whole, the moved directory with its edit.
#[test]
fn a_directory_move_with_an_edit_inside_it_lands_whole() {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    crate::sync::clear_sync_cache(&root);
    std::fs::create_dir_all(root.join("src/foo")).unwrap();
    std::fs::create_dir_all(root.join("src/stale/deep")).unwrap();
    std::fs::write(root.join("src/foo/a.rs"), "// \u{1F600}\npub fn a() {}\n").unwrap();
    std::fs::write(root.join("src/stale/deep/x.rs"), "x\n").unwrap();
    let uri = |rel: &str| format!("file://{}/{}", root.display(), rel);
    let edit = serde_json::json!({ "documentChanges": [
        { "kind": "rename", "oldUri": uri("src/foo"), "newUri": uri("src/bar") },
        { "textDocument": { "uri": uri("src/bar/a.rs"), "version": null }, "edits": at(1, 7, 8, "b") },
        { "kind": "delete", "uri": uri("src/stale"), "options": { "recursive": true } }
    ]});
    apply_workspace_edit(&root, &edit).unwrap();
    assert!(!root.join("src/foo").exists() && !root.join("src/stale").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("src/bar/a.rs")).unwrap(),
        "// \u{1F600}\npub fn b() {}\n"
    );
    let names: Vec<String> = std::fs::read_dir(root.join("src"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["bar"], "nothing set aside is left behind");
    crate::sync::clear_sync_cache(&root);
}

/// A rename onto a file that exists, without `overwrite`, would destroy that file: it is
/// refused, and the edit before it is undone.
#[test]
fn a_rename_onto_an_existing_file_is_refused_and_undone() {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    crate::sync::clear_sync_cache(&root);
    std::fs::write(root.join("lib.rs"), "pub fn lib() {}\n").unwrap();
    std::fs::write(root.join("other.rs"), "pub fn other() {}\n").unwrap();
    let before = tree(&root);
    let uri = |rel: &str| format!("file://{}/{}", root.display(), rel);
    let edit = serde_json::json!({ "documentChanges": [
        { "textDocument": { "uri": uri("lib.rs"), "version": null }, "edits": whole("changed\n") },
        { "kind": "rename", "oldUri": uri("other.rs"), "newUri": uri("lib.rs"), "options": { "overwrite": false } }
    ]});
    let err = apply_workspace_edit(&root, &edit).expect_err("lib.rs exists");
    assert!(format!("{err:#}").contains("already exists"), "{err:#}");
    assert_eq!(tree(&root), before);
    crate::sync::clear_sync_cache(&root);
}

/// LSP applies `documentChanges` in order: a text edit names the path as it is at that step.
/// After `a -> b` and `c -> a`, an edit of `a` is an edit of the file that was `c`, and one
/// of `b` is an edit of the file that was `a`.
#[test]
fn an_ordered_edit_names_each_path_as_it_is_at_that_step() {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    crate::sync::clear_sync_cache(&root);
    std::fs::write(root.join("a.rs"), "was a\n").unwrap();
    std::fs::write(root.join("c.rs"), "was c\n").unwrap();
    let uri = |rel: &str| format!("file://{}/{}", root.display(), rel);
    let edit = serde_json::json!({ "documentChanges": [
        { "kind": "rename", "oldUri": uri("a.rs"), "newUri": uri("b.rs") },
        { "kind": "rename", "oldUri": uri("c.rs"), "newUri": uri("a.rs") },
        { "textDocument": { "uri": uri("a.rs"), "version": null }, "edits": at(0, 5, 5, ", edited") },
        { "textDocument": { "uri": uri("b.rs"), "version": null }, "edits": at(0, 5, 5, ", edited") }
    ]});
    apply_workspace_edit(&root, &edit).unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("a.rs")).unwrap(),
        "was c, edited\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("b.rs")).unwrap(),
        "was a, edited\n"
    );
    assert!(!root.join("c.rs").exists());
    crate::sync::clear_sync_cache(&root);
}

/// An edit naming a path an earlier step moved away or deleted, and nothing recreated, was
/// computed against the checkout before the edit. Taken in order it names no file; sent to
/// wherever the file went, it could land on another one. It is refused and nothing stays.
#[test]
fn an_edit_naming_a_path_an_earlier_step_vacated_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    crate::sync::clear_sync_cache(&root);
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("old.rs"), "use crate::old;\n").unwrap();
    std::fs::write(root.join("src/a.rs"), "pub fn a() {}\n").unwrap();
    let before = tree(&root);
    let uri = |rel: &str| format!("file://{}/{}", root.display(), rel);
    let edits = [
        serde_json::json!({ "documentChanges": [
            { "kind": "rename", "oldUri": uri("old.rs"), "newUri": uri("new.rs") },
            { "textDocument": { "uri": uri("old.rs"), "version": null }, "edits": whole("use crate::new;\n") }
        ]}),
        serde_json::json!({ "documentChanges": [
            { "kind": "rename", "oldUri": uri("src"), "newUri": uri("dst") },
            { "textDocument": { "uri": uri("src/a.rs"), "version": null }, "edits": whole("pub fn b() {}\n") }
        ]}),
        serde_json::json!({ "documentChanges": [
            { "kind": "delete", "uri": uri("old.rs") },
            { "textDocument": { "uri": uri("old.rs"), "version": null }, "edits": whole("back\n") }
        ]}),
    ];
    for edit in &edits {
        let err = apply_workspace_edit(&root, edit).expect_err("the path was vacated");
        assert!(format!("{err:#}").contains("earlier step"), "{err:#}");
        assert_eq!(tree(&root), before, "{edit}");
    }
    crate::sync::clear_sync_cache(&root);
}

/// A path a move vacated and a later step created again is a new file: its edit lands
/// there, and the moved file keeps what it had.
#[test]
fn an_old_path_created_again_after_a_move_is_a_new_file() {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    crate::sync::clear_sync_cache(&root);
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("a.rs"), "old a\n").unwrap();
    std::fs::write(root.join("src/x.rs"), "old x\n").unwrap();
    let uri = |rel: &str| format!("file://{}/{}", root.display(), rel);
    let edit = serde_json::json!({ "documentChanges": [
        { "kind": "rename", "oldUri": uri("a.rs"), "newUri": uri("b.rs") },
        { "kind": "create", "uri": uri("a.rs") },
        { "textDocument": { "uri": uri("a.rs"), "version": null }, "edits": at(0, 0, 0, "new a\n") },
        { "kind": "rename", "oldUri": uri("src"), "newUri": uri("dst") },
        { "kind": "create", "uri": uri("src/x.rs") },
        { "textDocument": { "uri": uri("src/x.rs"), "version": null }, "edits": at(0, 0, 0, "new x\n") }
    ]});
    apply_workspace_edit(&root, &edit).unwrap();
    let read = |rel: &str| std::fs::read_to_string(root.join(rel)).unwrap();
    assert_eq!(read("a.rs"), "new a\n");
    assert_eq!(read("b.rs"), "old a\n");
    assert_eq!(read("src/x.rs"), "new x\n");
    assert_eq!(read("dst/x.rs"), "old x\n");
    crate::sync::clear_sync_cache(&root);
}

/// #1469: the preview a rename is validated on follows the edit's resource operations in
/// order. A module renamed from `old_name.rs` to `new_name.rs`, with `mod new_name;` and an edit
/// inside the moved file, is previewed with the file at its new path and the edit applied
/// there; the old path is left out, and nothing is written.
#[test]
fn a_preview_follows_a_renamed_file_to_its_new_path() {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/lib.rs"), "mod old_name;\n").unwrap();
    std::fs::write(root.join("src/old_name.rs"), "pub fn f() {}\n").unwrap();
    let before = tree(&root);
    let uri = |rel: &str| format!("file://{}/{}", root.display(), rel);
    let edit = serde_json::json!({ "documentChanges": [
        { "textDocument": { "uri": uri("src/lib.rs"), "version": null },
          "edits": at(0, 4, 12, "new_name") },
        { "kind": "rename", "oldUri": uri("src/old_name.rs"), "newUri": uri("src/new_name.rs") },
        { "textDocument": { "uri": uri("src/new_name.rs"), "version": null },
          "edits": at(0, 7, 8, "g") },
    ]});
    let (planned, moves) = crate::refactor::planned_texts(&root, &edit).unwrap();
    assert!(moves);
    let rel = |p: &std::path::Path| p.strip_prefix(&root).unwrap().display().to_string();
    let planned: Vec<(String, String)> = planned.iter().map(|(p, t)| (rel(p), t.clone())).collect();
    assert_eq!(
        planned,
        [
            ("src/lib.rs".to_string(), "mod new_name;\n".to_string()),
            ("src/new_name.rs".to_string(), "pub fn g() {}\n".to_string()),
        ]
    );
    assert_eq!(tree(&root), before, "a preview writes nothing");
}

/// A module with a folder: the folder moves as one operation, behind the edits of what is in it.
/// It was read as a file, and the rename ended with "cannot read src/shapes".
#[test]
fn a_preview_takes_the_folder_of_a_module_along() {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    std::fs::create_dir_all(root.join("src/shapes/flat")).unwrap();
    for (file, bytes) in [
        ("lib.rs", &b"mod shapes;\n"[..]),
        ("shapes.rs", b"mod round;\n"),
        ("shapes/round.rs", b"use super::shapes;\n"),
        ("shapes/flat/mod.rs", b"mod old;\n"),
        ("shapes/flat/old.rs", b""),
        ("shapes/notes.toml", b"[a]\n"),
        ("shapes/image.bin", &[0xff, 0xfe, 0]),
        // Neither is read: a script of the folder went to its own server, and what is no UTF-8 text
        // ended the rename.
        ("shapes/trial.py", b"import os\n"),
        ("shapes/latin.rs", b"// \xe9\n"),
    ] {
        std::fs::write(root.join("src").join(file), bytes).unwrap();
    }
    let before = tree(&root);
    let uri = |rel: &str| format!("file://{}/src/{rel}", root.display());
    let rename = |from: &str, to: &str| serde_json::json!({ "kind": "rename", "oldUri": uri(from), "newUri": uri(to) });
    let edit = serde_json::json!({ "documentChanges": [
        { "textDocument": { "uri": uri("lib.rs"), "version": null }, "edits": at(0, 4, 10, "forms") },
        { "textDocument": { "uri": uri("shapes/round.rs"), "version": null },
          "edits": at(0, 11, 17, "forms") },
        rename("shapes/flat/old.rs", "shapes/flat/new.rs"),
        rename("shapes.rs", "forms.rs"),
        rename("shapes", "forms"),
    ]});
    let planned = crate::refactor::planned(&root, &edit).unwrap();
    assert!(planned.moves_files);
    let rel = |p: &std::path::Path| {
        let below = p.strip_prefix(root.join("src")).unwrap();
        below.display().to_string().replace('\\', "/")
    };
    let mut texts: Vec<(String, String)> = planned
        .texts
        .iter()
        .map(|(p, t)| (rel(p), t.clone()))
        .collect();
    texts.sort();
    let text = |file: &str, text: &str| (file.to_string(), text.to_string());
    // Every source is there for the check, and what no check reads is not opened.
    assert_eq!(
        texts,
        [
            text("forms.rs", "mod round;\n"),
            text("forms/flat/mod.rs", "mod old;\n"),
            text("forms/flat/new.rs", ""),
            text("forms/round.rs", "use super::forms;\n"),
            text("lib.rs", "mod forms;\n"),
        ]
    );
    let mut moved: Vec<(String, String)> = planned
        .moved
        .iter()
        .map(|(to, from)| (rel(to), rel(from)))
        .collect();
    moved.sort();
    assert_eq!(
        moved,
        [
            text("forms.rs", "shapes.rs"),
            text("forms/flat/mod.rs", "shapes/flat/mod.rs"),
            text("forms/flat/new.rs", "shapes/flat/old.rs"),
            text("forms/image.bin", "shapes/image.bin"),
            text("forms/latin.rs", "shapes/latin.rs"),
            text("forms/notes.toml", "shapes/notes.toml"),
            text("forms/round.rs", "shapes/round.rs"),
            text("forms/trial.py", "shapes/trial.py"),
        ]
    );
    // What moved with its folder is still known to the steps behind that.
    let edit = serde_json::json!({ "documentChanges": [
        rename("shapes/flat", "shapes/level"),
        rename("shapes", "forms"),
        { "textDocument": { "uri": uri("forms/notes.toml"), "version": null },
          "edits": at(0, 1, 2, "b") },
    ]});
    let planned = crate::refactor::planned(&root, &edit).unwrap();
    let place = |file: &str| {
        let of = planned.moved.iter().find(|(_, from)| rel(from) == file);
        of.map(|(to, _)| rel(to)).unwrap()
    };
    assert_eq!(place("shapes/flat/mod.rs"), "forms/level/mod.rs");
    assert_eq!(place("shapes/image.bin"), "forms/image.bin");
    let notes = planned
        .texts
        .iter()
        .find(|(p, _)| p.ends_with("forms/notes.toml"));
    assert_eq!(notes.unwrap().1, "[b]\n");
    assert_eq!(tree(&root), before, "a preview writes nothing");
}

/// The path was followed: the folder that the link leads to went to the new name, and the crate
/// that had it there lost its module.
#[cfg(unix)]
#[test]
fn a_link_is_not_renamed() {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    std::fs::create_dir_all(root.join("common/shapes")).unwrap();
    std::fs::write(root.join("common/shapes/round.rs"), "").unwrap();
    std::os::unix::fs::symlink("common/shapes", root.join("shapes")).unwrap();
    let uri = |rel: &str| format!("file://{}/{rel}", root.display());
    let rename = |from: &str| {
        serde_json::json!({ "documentChanges": [
            { "kind": "rename", "oldUri": uri(from), "newUri": uri("forms") } ]})
    };
    let refused = apply_workspace_edit(&root, &rename("shapes")).unwrap_err();
    assert!(
        format!("{refused:#}").contains("shapes is a symbolic link"),
        "{refused:#}"
    );
    assert!(crate::refactor::planned(&root, &rename("shapes")).is_err());
    assert!(root.join("common/shapes/round.rs").is_file());
    // What is behind a link can move.
    assert!(crate::refactor::planned(&root, &rename("shapes/round.rs")).is_ok());
}
