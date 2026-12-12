/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A nested Rust project without a `prod-code.toml` of its own takes the run settings of the
//! workspace root's file; its own file, when it has one, wins as a whole.

use std::path::{Path, PathBuf};

use super::super::VerifyKind;
use super::super::plan::scoped::{plan_narrow, plan_scoped};

const ROOT_MITTS: &str = "[rust]\nrunner = \"mitts\"\ntoolchain = \"1.97.1\"\n";

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A root crate and, in `tools/app`, a separate Cargo workspace with one member `tools/app/lib`.
fn workspace(root_config: Option<&str>) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let package = |name: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n")
    };
    write(&root.join("Cargo.toml"), &package("top"));
    write(&root.join("src/lib.rs"), "pub fn f() {}\n");
    write(
        &root.join("tools/app/Cargo.toml"),
        "[workspace]\nmembers = [\"lib\"]\nresolver = \"2\"\n",
    );
    write(&root.join("tools/app/lib/Cargo.toml"), &package("inner"));
    write(&root.join("tools/app/lib/src/lib.rs"), "pub fn g() {}\n");
    if let Some(config) = root_config {
        write(&root.join("prod-code.toml"), config);
    }
    let hint = root.join("tools/app/lib");
    (dir, hint)
}

fn plan(
    dir: &tempfile::TempDir,
    hint: &Path,
    kind: VerifyKind,
    filter: Option<&str>,
) -> Vec<String> {
    plan_scoped(dir.path(), Some(hint), kind, filter)
        .expect("the plan is made")
        .command
}

#[test]
fn the_root_runner_and_toolchain_reach_a_nested_project() {
    let (dir, hint) = workspace(Some(ROOT_MITTS));
    let test = plan(&dir, &hint, VerifyKind::Test, None);
    assert_eq!(
        test[..4],
        ["env", "RUSTUP_TOOLCHAIN=1.97.1", "mitts", "test"],
        "{test:?}"
    );
    let filtered = plan(&dir, &hint, VerifyKind::Test, Some("price"));
    assert_eq!(filtered[2], "mitts", "{filtered:?}");
    assert_eq!(filtered.last().unwrap(), "price");
    assert!(!filtered.contains(&"--".to_string()), "{filtered:?}");
    let check = plan(&dir, &hint, VerifyKind::Check, None);
    assert_eq!(
        check[..4],
        ["env", "RUSTUP_TOOLCHAIN=1.97.1", "mitts", "check"],
        "{check:?}"
    );
    let lint = plan(&dir, &hint, VerifyKind::Lint, None);
    assert_eq!(lint[2..4], ["mitts", "clippy"], "{lint:?}");
}

#[test]
fn the_narrow_scope_check_accepts_the_nested_mitts_command() {
    let (dir, _) = workspace(Some(ROOT_MITTS));
    let source = dir.path().join("tools/app/lib/src/lib.rs");
    // A narrow Test run needs a filter; Check and Lint do not.
    for (kind, filter) in [
        (VerifyKind::Check, None),
        (VerifyKind::Lint, None),
        (VerifyKind::Test, Some("price")),
    ] {
        let planned = plan_narrow(dir.path(), Some(&source), kind, filter)
            .expect("a source file of the nested project is a narrow scope");
        assert_eq!(planned.subdir.as_deref(), Some("tools/app/lib"));
        assert_eq!(planned.command[2], "mitts", "{:?}", planned.command);
        assert!(
            planned.command.contains(&"inner".to_string()),
            "{:?}",
            planned.command
        );
    }
}

#[test]
fn a_root_command_is_used_for_the_nested_project() {
    let (dir, hint) = workspace(Some(
        "[commands.rust]\ntest = [\"make\", \"unit\", \"FILTER={filter}\"]\n",
    ));
    assert_eq!(
        plan(&dir, &hint, VerifyKind::Test, Some("price")),
        ["make", "unit", "FILTER=price"]
    );
}

#[test]
fn the_nested_file_wins_as_a_whole() {
    let (dir, hint) = workspace(Some(ROOT_MITTS));
    write(&hint.join("prod-code.toml"), "[rust]\nrunner = \"cargo\"\n");
    let test = plan(&dir, &hint, VerifyKind::Test, None);
    assert_eq!(test[..2], ["cargo", "test"], "{test:?}");
    // No toolchain key of its own: the root's toolchain is not merged in.
    assert!(
        !test.iter().any(|arg| arg.starts_with("RUSTUP_TOOLCHAIN")),
        "{test:?}"
    );
}

#[test]
fn without_a_root_file_the_nested_plan_is_mitts() {
    let (dir, hint) = workspace(None);
    let test = plan(&dir, &hint, VerifyKind::Test, Some("price"));
    assert_eq!(test[..2], ["mitts", "test"], "{test:?}");
}

#[test]
fn a_root_cargo_runner_reaches_the_nested_project() {
    let (dir, hint) = workspace(Some("[rust]\nrunner = \"cargo\"\n"));
    let test = plan(&dir, &hint, VerifyKind::Test, None);
    assert_eq!(test[..2], ["cargo", "test"], "{test:?}");
}
