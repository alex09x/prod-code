/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use crate::sync::engine_project;

type Placed = (Option<String>, Option<&'static str>);

fn placed(files: &[(&str, &str)], asked: &str) -> Placed {
    let dir = tempfile::tempdir().unwrap();
    for (file, text) in files {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let by_name = engine_project(dir.path(), std::path::Path::new(asked));
    let by_path = engine_project(dir.path(), &dir.path().join(asked));
    assert_eq!(by_name, by_path);
    by_path
}

/// Each crate had a server of its own, and none of them the uses in the other one (#2456).
#[test]
fn crates_that_share_a_file_have_one_server() {
    let package = "[package]\nname = \"it\"\n";
    let uses = "#[path = \"../../shared/x.rs\"]\npub mod x;\n";
    let files = [
        ("a/Cargo.toml", package),
        ("a/src/lib.rs", uses),
        ("b/Cargo.toml", package),
        ("b/src/lib.rs", uses),
        ("c/Cargo.toml", package),
        ("c/src/lib.rs", ""),
        ("shared/x.rs", "pub fn take() {}\n"),
    ];
    let top: Placed = (None, Some("rust"));
    for file in ["a/src/lib.rs", "b/tests/new.rs", "a", "shared/x.rs"] {
        assert_eq!(placed(&files, file), top, "{file}");
    }
    let own = |name: &str| (Some(name.to_string()), Some("rust"));
    assert_eq!(placed(&files, "c/src/lib.rs"), own("c"));

    // Another language at the top, and none that all agree on.
    let mut with_go = files.to_vec();
    with_go.push(("go.mod", "module it\n"));
    assert_eq!(placed(&with_go, "a/src/lib.rs"), own("a"));
    let mut with_web = files.to_vec();
    with_web.push(("web/package.json", "{}\n"));
    assert_eq!(placed(&with_web, "a/src/lib.rs"), top);
    assert_eq!(placed(&with_web, "shared/x.rs"), top);
}
