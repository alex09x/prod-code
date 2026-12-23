/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The help of the commands that start a Rust build names the project's Rust runner: Mitts
//! by default, Cargo only for a project that asks for it in `prod-code.toml`.

use super::Cli;
use clap::CommandFactory;

fn long_help(path: &[&str]) -> String {
    let mut command = Cli::command();
    for name in path {
        command = command
            .find_subcommand(name)
            .unwrap_or_else(|| panic!("no subcommand {name}"))
            .clone();
    }
    // Wrapping must not split a phrase the assertions look for.
    command
        .render_long_help()
        .to_string()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn assert_names_mitts_as_the_default(help: &str, what: &str) {
    assert!(
        help.contains("Mitts"),
        "{what} does not name Mitts:\n{help}"
    );
    assert!(
        help.contains("runner = \"cargo\""),
        "{what} does not say how to opt into Cargo:\n{help}"
    );
    for stale in ["cargo check", "cargo clippy", "cargo test", "cargo bench"] {
        assert!(
            !help.contains(stale),
            "{what} still says `{stale}`:\n{help}"
        );
    }
}

#[test]
fn check_test_lint_and_bench_help_name_mitts_as_the_default_rust_runner() {
    for name in ["check", "test", "lint", "benchmarks", "validate"] {
        assert_names_mitts_as_the_default(&long_help(&[name]), &format!("`{name}` help"));
    }
}

#[test]
fn the_compile_option_of_a_refactoring_command_names_mitts_as_the_default() {
    for name in [
        "schema-rename",
        "encapsulate-field",
        "extract-parameter",
        "parameter-object",
    ] {
        assert_names_mitts_as_the_default(&long_help(&[name]), &format!("`{name}` help"));
    }
}

#[test]
fn exec_help_example_uses_the_default_rust_runner() {
    let help = long_help(&["exec"]);
    assert!(help.contains("mitts test -p my-crate"), "{help}");
    assert!(!help.contains("cargo test"), "{help}");
}

#[test]
fn exec_help_names_the_exit_code_of_a_command_without_a_result() {
    let help = long_help(&["exec"]);
    assert!(help.contains("Exit code: the command's own"), "{help}");
    assert!(
        help.contains("125 when prod-code has no exit code"),
        "{help}"
    );
}
