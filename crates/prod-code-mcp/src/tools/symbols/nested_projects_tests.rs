/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::*;
use std::time::Duration;
use tokio::time::Instant;

/// A Cargo workspace with a Swift package, a loose Python script and a crate the workspace
/// leaves out, each with several files.
fn mixed_checkout() -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .prefix("nested-projects")
        .tempdir()
        .unwrap();
    let write = |path: &str, text: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/a\"]\nexclude = [\"tools/own\"]\n",
    );
    for member in ["crates/a", "tools/own"] {
        write(
            &format!("{member}/Cargo.toml"),
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
        );
        for n in 0..5 {
            write(&format!("{member}/src/m{n}.rs"), "pub struct Ordinary;\n");
        }
    }
    write("apps/mac/Package.swift", "// swift-tools-version: 6.0\n");
    write("apps/mac/Sources/App/View.swift", "final class Wanted {}\n");
    write("scripts/run.py", "wanted_script = 1\n");
    dir
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

/// A project above the checkout says nothing about the files in it (#2412).
#[test]
fn the_anchor_is_not_looked_for_above_the_checkout() {
    let above = tempfile::tempdir().unwrap();
    std::fs::write(
        above.path().join("Cargo.toml"),
        "[package]\nname = \"up\"\n",
    )
    .unwrap();
    let checkout = above.path().join("notes");
    std::fs::create_dir_all(checkout.join("tool/src")).unwrap();
    std::fs::write(checkout.join("README.md"), "# Notes\n").unwrap();
    std::fs::write(checkout.join("tool/src/lib.rs"), "pub struct Other;\n").unwrap();
    assert!(representative_source_file(&checkout).is_some());
    std::fs::create_dir(checkout.join(".git")).unwrap();
    assert_eq!(representative_source_file(&checkout), None);
}

/// Without a `.git` the search for a directory with a project in it went up to `/`, and read
/// `/usr/src` whole on the way.
#[test]
fn a_project_beside_a_directory_without_git_is_not_looked_for() {
    let above = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| {
        let path = above.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("beside/Cargo.toml", "[package]\nname = \"beside\"\n");
    write("loose/src/lib.rs", "pub struct Other;\n");
    let loose = above.path().join("loose");
    assert_eq!(representative_source_file(&loose), None);
    write("loose/tool/Cargo.toml", "[package]\nname = \"tool\"\n");
    assert!(representative_source_file(&loose).is_some());
}

/// The kept answers are the ones `engine_project` gives for each file on its own.
#[test]
fn shared_lookups_place_every_file_as_a_single_one_does() {
    let dir = mixed_checkout();
    let mut placed = FileProjects::new(dir.path());
    let mut files = 0;
    for path in source_files(dir.path()) {
        let Some(engine) = crate::sync::engine_for_file(&path) else {
            continue;
        };
        assert_eq!(
            *placed.of(&path, engine),
            crate::sync::engine_project(dir.path(), &path),
            "{}",
            path.display()
        );
        files += 1;
    }
    assert!(files > 12, "{files}");
}

/// A name no file has cost a look at every directory above every file, twice: 25 s in this
/// repository (#2363). Both walks now share one look per directory and language.
#[test]
fn a_search_looks_at_a_directory_once_in_both_walks() {
    let dir = mixed_checkout();
    let mut placed = FileProjects::new(dir.path());
    assert!(projects_naming(&mut placed, "NoSuchThing", soon()).is_empty());
    let looks = placed.placed.len();
    // crates/a and tools/own have one source directory each and ten Rust files in them.
    let rust = placed.placed.keys().filter(|(_, e)| *e == "rust").count();
    assert_eq!(rust, 2, "{:?}", placed.placed);

    // Without its manifests the checkout has other projects: the second walk does not look
    // at a directory the first one placed.
    std::fs::remove_file(dir.path().join("tools/own/Cargo.toml")).unwrap();
    let anchors = nested_project_anchors(&mut placed, soon());
    assert!(
        anchors
            .iter()
            .any(|(_, subpath, engine)| subpath == "tools/own" && *engine == "rust"),
        "{anchors:?}"
    );
    let rust = placed.placed.keys().filter(|(_, e)| *e == "rust").count();
    assert_eq!(rust, 2, "{looks} looks before, now {:?}", placed.placed);
}

/// The projects that name the word are still found.
#[test]
fn a_named_nested_project_is_found() {
    let dir = mixed_checkout();
    let mut placed = FileProjects::new(dir.path());
    let found: Vec<_> = projects_naming(&mut placed, "Wanted", soon())
        .into_iter()
        .map(|(_, subpath, engine)| (subpath, engine))
        .collect();
    assert_eq!(found, [("apps/mac".to_string(), "swift")]);
}

/// The deadline was looked at only for a file of another project, so a checkout of nothing but
/// its own files was walked to the end however late it was.
#[test]
fn a_late_search_stops_at_the_root_projects_own_files() {
    let dir = mixed_checkout();
    let mut placed = FileProjects::new(dir.path());
    assert!(projects_naming(&mut placed, "Wanted", Instant::now()).is_empty());
    assert!(placed.placed.is_empty(), "{:?}", placed.placed);
}
