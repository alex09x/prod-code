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

fn words(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| item.to_string()).collect()
}

fn mitts(args: &[&str]) -> Result<Vec<String>> {
    RustRunner::Mitts.argv(words(args))
}

#[test]
fn no_file_or_key_is_mitts_and_the_keys_are_checked() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        RustRunner::load_within(dir.path(), dir.path()).unwrap(),
        RustRunner::Mitts
    );
    assert_eq!(
        RustRunner::from_toml("[rust]\nfeatures = \"all\"\n").unwrap(),
        RustRunner::Mitts
    );
    assert_eq!(
        RustRunner::from_toml("[rust]\nrunner = \"mitts\"\n").unwrap(),
        RustRunner::Mitts
    );
    assert_eq!(
        RustRunner::from_toml("[rust]\nrunner = \"cargo\"\n").unwrap(),
        RustRunner::Cargo
    );
    let error = RustRunner::from_toml("[rust]\nrunner = \"other\"\n").unwrap_err();
    assert!(error.to_string().contains("[rust] runner"), "{error:#}");
}

#[test]
fn the_nearest_file_decides() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("app");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(root.path().join(FILE_NAME), "[rust]\nrunner = \"cargo\"\n").unwrap();
    assert_eq!(
        RustRunner::load_within(&project, root.path()).unwrap(),
        RustRunner::Cargo
    );
    std::fs::write(project.join(FILE_NAME), "[rust]\nrunner = \"mitts\"\n").unwrap();
    assert_eq!(
        RustRunner::load_within(&project, root.path()).unwrap(),
        RustRunner::Mitts
    );
}

#[test]
fn mapped_subcommands_become_mitts() {
    assert_eq!(
        mitts(&["cargo", "check", "--workspace", "--message-format=json"]).unwrap(),
        words(&["mitts", "check", "--workspace", "--message-format=json"])
    );
    assert_eq!(
        mitts(&["cargo", "clippy", "--workspace", "--", "-D", "warnings"]).unwrap(),
        words(&["mitts", "clippy", "--workspace", "--", "-D", "warnings"])
    );
    assert_eq!(
        mitts(&["cargo", "test", "-p", "demo", "--", "price"]).unwrap(),
        words(&["mitts", "test", "-p", "demo", "price"])
    );
    assert_eq!(
        mitts(&["cargo", "bench", "--workspace", "--", "price"]).unwrap(),
        words(&["mitts", "bench", "--workspace", "price"])
    );
    assert_eq!(
        mitts(&["cargo", "llvm-cov", "--lib", "--summary-only"]).unwrap(),
        words(&["mitts", "llvm-cov", "--lib", "--summary-only"])
    );
    assert_eq!(mitts(&["go", "test"]).unwrap(), words(&["go", "test"]));
}

#[test]
fn what_mitts_cannot_express_is_refused_by_name() {
    let cases: [&[&str]; 6] = [
        &["cargo", "test", "--", "--exact", "price"],
        &["cargo", "test", "--", "a", "b"],
        &["cargo", "bench", "--", "--nocapture"],
        &["cargo", "fmt", "--check"],
        &["cargo", "llvm-cov", "--no-report", "--lib"],
        &["cargo"],
    ];
    for case in cases {
        let error = mitts(case).unwrap_err().to_string();
        assert!(error.contains("[rust] runner = \"cargo\""), "{error}");
        assert!(error.contains("[commands.rust]"), "{error}");
    }
}

#[test]
fn cargo_leaves_the_argv_alone() {
    let planned = words(&["cargo", "fmt", "--", "--check", "x"]);
    assert_eq!(RustRunner::Cargo.argv(planned.clone()).unwrap(), planned);
}
