/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A Rust workspace whose CI workflows or root instructions require Mitts is not planned as
//! Cargo when `prod-code.toml` names no runner (#2165). The workspace here is shaped like the
//! public one the issue was reported on: a CI workflow that runs Mitts, a contributing guide
//! that lists Cargo, and no `prod-code.toml`, `AGENTS.md` or `CLAUDE.md`.

use std::path::{Path, PathBuf};

use super::super::VerifyKind;
use super::super::plan::scoped::plan_scoped;

const FILTER: &str = "the_command_line_gives_default_events_threads_and_sides";

const XREF_CI: &str = "name: ci\non: [push]\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4\n      - name: Install Mitts\n        run: curl -fsSL https://mittsbuild.com/install.sh | sh\n      - run: mitts --version\n      - run: mitts fmt --all --check\n      - run: mitts check --bin xref\n      - run: mitts clippy --all-targets -- -D warnings\n      - run: mitts test --workspace\n      - run: mitts test --bin xref\n";

const CARGO_GUIDE: &str = "# Contributing\n\n    cargo build\n    cargo test\n    cargo fmt --all\n    cargo clippy --all-targets -- -D warnings\n";

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A single-package Rust workspace with a contributing guide and nothing else.
fn rust_workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        &root.join("Cargo.toml"),
        "[package]\nname = \"xref\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(&root.join("src/main.rs"), "fn main() {}\n");
    write(&root.join("CONTRIBUTING.md"), CARGO_GUIDE);
    dir
}

fn with_workflow(name: &str, text: &str) -> tempfile::TempDir {
    let dir = rust_workspace();
    write(&dir.path().join(".github/workflows").join(name), text);
    dir
}

fn with_file(name: &str, text: &str) -> tempfile::TempDir {
    let dir = rust_workspace();
    write(&dir.path().join(name), text);
    dir
}

fn plan(dir: &tempfile::TempDir, kind: VerifyKind, filter: Option<&str>) -> Vec<String> {
    plan_scoped(dir.path(), None, kind, filter)
        .unwrap_or_else(|error| panic!("{kind:?} was refused: {error:#}"))
        .command
}

fn refusal(dir: &tempfile::TempDir, kind: VerifyKind, filter: Option<&str>) -> String {
    match plan_scoped(dir.path(), None, kind, filter) {
        Ok(planned) => panic!("{kind:?} planned {:?}, expected a refusal", planned.command),
        Err(error) => format!("{error:#}"),
    }
}

fn assert_cargo(dir: &tempfile::TempDir) {
    assert_eq!(plan(dir, VerifyKind::Check, None)[..2], ["cargo", "check"]);
    assert_eq!(plan(dir, VerifyKind::Lint, None)[..2], ["cargo", "clippy"]);
    let test = plan(dir, VerifyKind::Test, Some(FILTER));
    assert_eq!(test[..2], ["cargo", "test"], "{test:?}");
}

fn assert_refused(dir: &tempfile::TempDir, source: &str) {
    for (kind, filter) in [
        (VerifyKind::Test, Some(FILTER)),
        (VerifyKind::Check, None),
        (VerifyKind::Lint, None),
        (VerifyKind::Test, None),
    ] {
        let message = refusal(dir, kind, filter);
        for needle in [
            source,
            "[rust] runner = \"mitts\"",
            "\"cargo\"",
            "prod-code.toml",
            "code_exec",
        ] {
            assert!(message.contains(needle), "{needle}: {message}");
        }
    }
}

#[test]
fn a_workflow_that_runs_mitts_refuses_check_lint_and_a_filtered_test() {
    let dir = with_workflow("ci.yml", XREF_CI);
    assert_refused(&dir, ".github/workflows/ci.yml");
}

#[test]
fn a_yaml_workflow_counts_and_the_first_file_found_is_named() {
    let dir = with_workflow(
        "release.yaml",
        "jobs:\n  b:\n    steps:\n      - run: mitts build --release\n",
    );
    assert_refused(&dir, ".github/workflows/release.yaml");
}

#[test]
fn a_workflow_that_only_installs_or_formats_is_not_a_requirement() {
    let install = "steps:\n  - name: Install Mitts\n    run: curl -fsSL https://mittsbuild.com/install.sh | sh\n  - run: mitts --version\n  - run: mitts fmt --all --check\n";
    assert_cargo(&with_workflow("ci.yml", install));
}

#[test]
fn a_commented_out_mitts_command_is_not_a_requirement() {
    let text = "steps:\n  # - run: mitts test --workspace\n    #   run: mitts clippy\n  - run: cargo test --workspace\n";
    assert_cargo(&with_workflow("ci.yml", text));
}

#[test]
fn a_file_that_is_not_a_workflow_is_ignored() {
    let dir = with_workflow("ci.txt", XREF_CI);
    write(&dir.path().join(".github/ci.yml"), XREF_CI);
    write(&dir.path().join(".github/workflows/sub/ci.yml"), XREF_CI);
    assert_cargo(&dir);
}

#[test]
fn a_wrapped_instruction_that_requires_mitts_is_refused() {
    let dir = with_file(
        "AGENTS.md",
        "# Rules\n\nAll Rust builds and tests must use\nMitts.\n",
    );
    assert_refused(&dir, "AGENTS.md");
    let dir = with_file("CLAUDE.md", "No Cargo, use Mitts for all builds.\n");
    assert_refused(&dir, "CLAUDE.md");
}

#[test]
fn an_instruction_that_forbids_mitts_is_not_a_requirement() {
    for text in [
        "Never use Mitts; use Cargo for all builds.\n",
        "Do not use mitts here. Builds and tests run with Cargo.\n",
    ] {
        assert_cargo(&with_file("AGENTS.md", text));
    }
}

#[test]
fn an_explicit_runner_and_a_project_command_win_over_detection() {
    let dir = with_workflow("ci.yml", XREF_CI);
    write(
        &dir.path().join("prod-code.toml"),
        "[rust]\nrunner = \"cargo\"\n",
    );
    assert_cargo(&dir);

    write(
        &dir.path().join("prod-code.toml"),
        "[rust]\nrunner = \"mitts\"\n",
    );
    let test = plan(&dir, VerifyKind::Test, Some(FILTER));
    assert_eq!(test[..2], ["mitts", "test"], "{test:?}");
    assert_eq!(test.last().unwrap(), FILTER, "{test:?}");
    assert!(!test.contains(&"--".to_string()), "{test:?}");
    assert_eq!(plan(&dir, VerifyKind::Check, None)[..2], ["mitts", "check"]);
    assert_eq!(plan(&dir, VerifyKind::Lint, None)[..2], ["mitts", "clippy"]);

    write(
        &dir.path().join("prod-code.toml"),
        "[commands.rust]\ntest = [\"make\", \"unit\", \"FILTER={filter}\"]\n",
    );
    assert_eq!(
        plan(&dir, VerifyKind::Test, Some("price")),
        ["make", "unit", "FILTER=price"]
    );
    // The command table covers the test command only: check is still refused.
    assert!(refusal(&dir, VerifyKind::Check, None).contains("workflows/ci.yml"));
}

#[test]
fn a_workspace_with_no_evidence_plans_cargo() {
    assert_cargo(&rust_workspace());
}

#[test]
fn mitts_marker_files_do_not_choose_the_runner() {
    let dir = rust_workspace();
    write(&dir.path().join(".mitts/config.toml"), "[build]\n");
    write(&dir.path().join("mitts.toml"), "[build]\n");
    write(&dir.path().join(".mitts.toml"), "[build]\n");
    assert_cargo(&dir);
}

/// A root crate and, in `tools/app`, a separate Cargo workspace with one member `tools/app/lib`.
fn nested(root_workflow: bool) -> (tempfile::TempDir, PathBuf) {
    let dir = rust_workspace();
    let root = dir.path();
    let package = |name: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n")
    };
    write(
        &root.join("tools/app/Cargo.toml"),
        "[workspace]\nmembers = [\"lib\"]\nresolver = \"2\"\n",
    );
    write(&root.join("tools/app/lib/Cargo.toml"), &package("inner"));
    write(&root.join("tools/app/lib/src/lib.rs"), "pub fn g() {}\n");
    if root_workflow {
        write(&root.join(".github/workflows/ci.yml"), XREF_CI);
    }
    let hint = root.join("tools/app/lib");
    (dir, hint)
}

#[test]
fn a_nested_project_is_refused_like_its_workspace() {
    let (dir, hint) = nested(true);
    for (kind, filter) in [
        (VerifyKind::Check, None),
        (VerifyKind::Lint, None),
        (VerifyKind::Test, Some("price")),
    ] {
        let error = plan_scoped(dir.path(), Some(&hint), kind, filter)
            .err()
            .unwrap_or_else(|| panic!("{kind:?} of the nested project was planned"));
        let message = format!("{error:#}");
        assert!(message.contains(".github/workflows/ci.yml"), "{message}");
        assert!(message.contains("code_exec"), "{message}");
    }
}

#[test]
fn a_nested_file_that_sets_a_runner_ends_the_refusal() {
    let (dir, hint) = nested(true);
    write(&hint.join("prod-code.toml"), "[rust]\nrunner = \"cargo\"\n");
    let planned = plan_scoped(dir.path(), Some(&hint), VerifyKind::Test, Some("price"))
        .expect("the nested file sets the runner")
        .command;
    assert_eq!(planned[..2], ["cargo", "test"], "{planned:?}");
}

#[test]
fn a_nested_project_without_evidence_plans_cargo() {
    let (dir, hint) = nested(false);
    let planned = plan_scoped(dir.path(), Some(&hint), VerifyKind::Test, Some("price"))
        .expect("no evidence, no refusal")
        .command;
    assert_eq!(planned[..2], ["cargo", "test"], "{planned:?}");
}
