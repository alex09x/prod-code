/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::path::{Path, PathBuf};

use serde_json::json;

use super::*;
use crate::tools::symbols::type_members::collect_members;

const KIND: &str = "pub enum Kind { A }\nimpl Kind {\n    pub fn of() {}\n}\n";

/// A crate whose `outer` re-exports `Kind` from `pub mod inner`, with a second `Kind` that has
/// its own `of` in `other`, and `renamed` and `globbed` modules that re-export it differently.
fn fixture() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
        ),
        (
            "src/lib.rs",
            "pub mod outer;\npub mod other;\npub mod renamed;\npub mod globbed;\n",
        ),
        ("src/outer.rs", "pub mod inner;\npub use inner::Kind;\n"),
        ("src/outer/inner.rs", KIND),
        ("src/other.rs", KIND),
        (
            "src/renamed.rs",
            "pub mod inner;\npub use inner::Kind as Other;\n",
        ),
        ("src/renamed/inner.rs", KIND),
        ("src/globbed.rs", "pub mod inner;\npub use inner::*;\n"),
        ("src/globbed/inner.rs", KIND),
        (
            "src/grouped.rs",
            "pub mod inner;\npub use {inner::Other, sibling::Kind};\n",
        ),
        ("src/grouped/inner.rs", KIND),
        (
            "src/commented.rs",
            "mod inner;\n// pub use inner::Kind;\n/* pub use inner::Kind; */\n",
        ),
        ("src/commented/inner.rs", KIND),
        (
            "src/nested.rs",
            "pub mod inner;\nmod hidden {\n    mod inner { pub struct Kind; }\n    pub use inner::Kind;\n}\n",
        ),
        ("src/nested/inner.rs", KIND),
        (
            "src/braced.rs",
            "pub mod inner;\npub use inner::{Kind, Other};\n",
        ),
        ("src/braced/inner.rs", KIND),
    ];
    for (name, text) in files {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    (dir, root)
}

/// The outline rust-analyzer gives for `KIND`: the enum, and the impl with its method.
fn outline() -> serde_json::Value {
    let at = |line: u32| json!({ "start": { "line": line, "character": 11 }, "end": { "line": line, "character": 13 } });
    json!([
        { "name": "Kind", "kind": 10, "selectionRange": at(0), "children": [] },
        { "name": "impl Kind", "kind": 5, "selectionRange": at(1), "children": [
            { "name": "of", "kind": 6, "selectionRange": at(2) }
        ] }
    ])
}

fn found(root: &Path, file: &str, owner: &[&str]) -> usize {
    let mut out = Vec::new();
    collect_members(
        &outline(),
        root,
        &root.join(file),
        owner,
        "of",
        &[],
        &mut out,
    )
    .unwrap();
    out.len()
}

fn hit(root: &Path, file: &str) -> SymbolHit {
    SymbolHit {
        path: root.join(file),
        name: "of".to_string(),
        kind: "Function",
        container: Some("impl Kind".to_string()),
        line: 3,
        col: 12,
    }
}

#[test]
fn a_member_resolves_through_the_re_export_of_its_owner() {
    let (_dir, root) = fixture();
    for owner in [&["crate", "outer", "Kind"][..], &["outer", "Kind"][..]] {
        assert_eq!(found(&root, "src/outer/inner.rs", owner), 1, "{owner:?}");
        assert!(qualifier_matches_or_reexported(
            &root,
            &hit(&root, "src/outer/inner.rs"),
            owner
        ));
    }
}

#[test]
fn the_other_kind_is_not_reached_through_outer() {
    let (_dir, root) = fixture();
    let owner = ["crate", "outer", "Kind"];
    assert_eq!(found(&root, "src/other.rs", &owner), 0);
    assert!(!qualifier_matches_or_reexported(
        &root,
        &hit(&root, "src/other.rs"),
        &owner
    ));
}

#[test]
fn a_path_naming_the_real_module_returns_that_kinds_member() {
    let (_dir, root) = fixture();
    let owner = ["crate", "other", "Kind"];
    assert_eq!(found(&root, "src/other.rs", &owner), 1);
    assert_eq!(found(&root, "src/outer/inner.rs", &owner), 0);
    assert!(qualifier_matches_or_reexported(
        &root,
        &hit(&root, "src/other.rs"),
        &owner
    ));
    assert!(!qualifier_matches_or_reexported(
        &root,
        &hit(&root, "src/outer/inner.rs"),
        &owner
    ));
}

#[test]
fn a_bare_owner_stays_ambiguous() {
    let (_dir, root) = fixture();
    let total =
        found(&root, "src/outer/inner.rs", &["Kind"]) + found(&root, "src/other.rs", &["Kind"]);
    assert_eq!(total, 2);
}

#[test]
fn a_renamed_or_glob_re_export_is_not_followed() {
    let (_dir, root) = fixture();
    for module in ["renamed", "globbed"] {
        let owner = ["crate", module, "Kind"];
        let file = format!("src/{module}/inner.rs");
        assert_eq!(found(&root, &file, &owner), 0, "{module}");
        assert!(
            !qualifier_matches_or_reexported(&root, &hit(&root, &file), &owner),
            "{module}"
        );
    }
}

#[test]
fn the_exported_path_must_lead_to_the_declaring_module() {
    let (_dir, root) = fixture();
    // `pub use {inner::Other, sibling::Kind}` exports `sibling::Kind`, not the `Kind` of `inner`.
    let owner = ["crate", "grouped", "Kind"];
    assert_eq!(found(&root, "src/grouped/inner.rs", &owner), 0);
    assert!(!qualifier_matches_or_reexported(
        &root,
        &hit(&root, "src/grouped/inner.rs"),
        &owner
    ));
}

#[test]
fn a_commented_out_export_is_not_an_export() {
    let (_dir, root) = fixture();
    let owner = ["crate", "commented", "Kind"];
    assert_eq!(found(&root, "src/commented/inner.rs", &owner), 0);
    assert!(!qualifier_matches_or_reexported(
        &root,
        &hit(&root, "src/commented/inner.rs"),
        &owner
    ));
}

#[test]
fn an_export_inside_a_nested_module_is_not_the_modules_own() {
    let (_dir, root) = fixture();
    let nested = ["crate", "nested", "Kind"];
    assert_eq!(found(&root, "src/nested/inner.rs", &nested), 0);
    // A `use` group of the module itself is still followed.
    let braced = ["crate", "braced", "Kind"];
    assert_eq!(found(&root, "src/braced/inner.rs", &braced), 1);
}

#[test]
fn a_longer_owner_name_is_not_the_re_exported_one() {
    let (_dir, root) = fixture();
    let mut longer = hit(&root, "src/outer/inner.rs");
    longer.container = Some("impl AsyncKind".to_string());
    assert!(!qualifier_matches_or_reexported(
        &root,
        &longer,
        &["outer", "Kind"]
    ));
}
