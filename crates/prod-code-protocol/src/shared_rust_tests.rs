/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::SharedRust;
use std::path::{Path, PathBuf};

const PACKAGE: &str = "[package]\nname = \"it\"\n";
const USES: &str = "#[path = \"../../shared/x.rs\"]\npub mod x;\n";

fn shared(files: &[(&str, &str)]) -> SharedRust {
    let dir = tempfile::tempdir().unwrap();
    for (file, text) in files {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let files = files.iter().map(|it| PathBuf::from(it.0)).collect();
    SharedRust::of(dir.path(), &files)
}

fn told<'t>(paths: impl IntoIterator<Item = &'t PathBuf>) -> String {
    let paths = paths.into_iter().map(|it| it.to_str().unwrap());
    paths.collect::<Vec<_>>().join(" ")
}

#[test]
fn crates_that_compile_one_file_beside_them_are_opened_together() {
    let found = shared(&[
        ("a/Cargo.toml", PACKAGE),
        ("a/src/lib.rs", USES),
        ("b/Cargo.toml", PACKAGE),
        ("b/src/lib.rs", USES),
        ("c/Cargo.toml", PACKAGE),
        ("c/src/lib.rs", "pub mod own;\n"),
        ("c/src/own.rs", ""),
        (
            "shared/x.rs",
            "mod deep; // `mod gone;`\ninclude!(\"part.rs\");\n",
        ),
        ("shared/deep.rs", ""),
        ("shared/part.rs", ""),
        ("shared/other.rs", ""),
    ]);
    assert_eq!(told(&found.projects), "a b");
    assert_eq!(
        told(&found.files),
        "shared/deep.rs shared/part.rs shared/x.rs"
    );
    let is_there = |it: &str| found.has(Path::new(it));
    assert!(is_there("a") && is_there("a/tests/new.rs"));
    assert!(is_there("shared") && is_there("shared/deep.rs") && is_there("shared/new.rs"));
    assert!(!is_there("c/src/lib.rs") && !is_there("ab/x.rs") && !is_there("shared/sub/x.rs"));
}

#[test]
fn a_file_of_another_crate_joins_the_two() {
    let found = shared(&[
        ("a/Cargo.toml", PACKAGE),
        ("a/src/lib.rs", ""),
        ("a/src/x.rs", ""),
        ("b/Cargo.toml", PACKAGE),
        (
            "b/build.rs",
            "#[cfg_attr(unix, path = \"../a/src/x.rs\")]\nmod x;\n",
        ),
    ]);
    assert_eq!(told(&found.projects), "a b");
    assert_eq!(told(&found.files), "");
}

/// The server of a workspace has the files of all of its members already.
#[test]
fn members_of_one_workspace_are_one_project() {
    let inside = [
        ("srv/Cargo.toml", "[workspace]\nmembers = [\"a\", \"b\"]\n"),
        ("srv/a/Cargo.toml", PACKAGE),
        ("srv/a/src/lib.rs", USES),
        ("srv/b/Cargo.toml", PACKAGE),
        ("srv/b/src/lib.rs", USES),
        ("srv/shared/x.rs", ""),
    ];
    assert_eq!(shared(&inside), SharedRust::default());
    let mut outside = inside.to_vec();
    outside.push(("cli/Cargo.toml", PACKAGE));
    outside.push(("cli/src/main.rs", "include!(\"../../srv/shared/x.rs\");\n"));
    assert_eq!(told(&shared(&outside).projects), "cli srv");
}

#[test]
fn nothing_is_joined_without_need() {
    let own = [
        ("a/Cargo.toml", PACKAGE),
        ("a/src/lib.rs", USES),
        ("shared/x.rs", ""),
    ];
    assert_eq!(
        told(&shared(&own).projects),
        "a",
        "nobody else has the file"
    );
    let mut top = own.to_vec();
    top.push(("Cargo.toml", "[workspace]\nmembers = [\"a\"]\n"));
    assert_eq!(shared(&top), SharedRust::default());
    let leads_out = [
        ("a/Cargo.toml", PACKAGE),
        (
            "a/src/lib.rs",
            "#[path = \"../../../x.rs\"]\nmod x;\n#[path = \"/etc/x.rs\"]\nmod y;\n#[path = \"gone.rs\"]\nmod z;\n",
        ),
    ];
    assert_eq!(shared(&leads_out), SharedRust::default());
}
