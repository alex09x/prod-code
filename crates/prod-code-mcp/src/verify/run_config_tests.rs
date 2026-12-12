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

fn parse(text: &str) -> RunConfig {
    toml::from_str(text).expect("the settings parse")
}

fn words(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| item.to_string()).collect()
}

#[test]
fn no_file_and_no_keys_change_nothing() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(RunConfig::load(dir.path()), RunConfig::default());
    // The Rust analysis options in the same file are not run settings.
    std::fs::write(
        dir.path().join("prod-code.toml"),
        "[rust]\nfeatures = \"all\"\nsysroot = true\n[cluster]\npin = \"auto\"\n",
    )
    .unwrap();
    assert_eq!(RunConfig::load(dir.path()), RunConfig::default());
    std::fs::write(dir.path().join("prod-code.toml"), "this is = not [toml").unwrap();
    assert_eq!(RunConfig::load(dir.path()), RunConfig::default());
}

#[test]
fn a_project_names_its_command_and_where_the_filter_goes() {
    let config = parse(
        "[commands.python]\ntest = [\"python3\", \"-m\", \"pytest\", \"-q\", \"{filter}\"]\ncheck = [\"mypy\", \".\"]\n",
    );
    assert!(config.has_command("python", VerifyKind::Test));
    assert!(!config.has_command("python", VerifyKind::Lint));
    assert!(!config.has_command("rust", VerifyKind::Test));
    assert_eq!(
        config
            .command_for("python", VerifyKind::Test, Some("price"))
            .unwrap(),
        Some(words(&["python3", "-m", "pytest", "-q", "price"]))
    );
    // With no filter the argument that places it is left out.
    assert_eq!(
        config
            .command_for("python", VerifyKind::Test, None)
            .unwrap(),
        Some(words(&["python3", "-m", "pytest", "-q"]))
    );
    assert_eq!(
        config
            .command_for("python", VerifyKind::Check, None)
            .unwrap(),
        Some(words(&["mypy", "."]))
    );
    assert_eq!(
        config
            .command_for("python", VerifyKind::Lint, None)
            .unwrap(),
        None
    );
}

#[test]
fn a_filter_the_command_has_no_place_for_is_refused_not_dropped() {
    let config = parse("[commands.python]\ncheck = [\"mypy\", \".\"]\ntest = []\n");
    let error = config
        .command_for("python", VerifyKind::Check, Some("price"))
        .unwrap_err();
    assert!(error.to_string().contains("no {filter}"), "{error:#}");
    let error = config
        .command_for("python", VerifyKind::Test, None)
        .unwrap_err();
    assert!(error.to_string().contains("is empty"), "{error:#}");
}

#[test]
fn the_rust_runner_turns_cargo_commands_into_mitts_ones() {
    let config = parse("[rust]\nrunner = \"mitts\"\n");
    let plan = |args: &[&str]| config.finish("rust", false, words(args)).unwrap();
    assert_eq!(
        plan(&[
            "cargo",
            "check",
            "--workspace",
            "--all-targets",
            "--message-format=json"
        ]),
        words(&[
            "mitts",
            "check",
            "--workspace",
            "--all-targets",
            "--message-format=json"
        ])
    );
    assert_eq!(
        plan(&["cargo", "clippy", "--workspace", "--", "-D", "warnings"]),
        words(&["mitts", "clippy", "--workspace", "--", "-D", "warnings"])
    );
    assert_eq!(
        plan(&["cargo", "test", "--workspace"]),
        words(&["mitts", "test", "--workspace"])
    );
    // The filter moves from after `--` to a test name.
    assert_eq!(
        plan(&["cargo", "test", "-p", "demo", "--", "price"]),
        words(&["mitts", "test", "-p", "demo", "price"])
    );
    // Only a command that is not Cargo stays as it is.
    assert_eq!(
        plan(&["go", "test", "./..."]),
        words(&["go", "test", "./..."])
    );
}

#[test]
fn a_test_argument_mitts_would_drop_is_refused() {
    let config = parse("[rust]\nrunner = \"mitts\"\n");
    for tail in [
        &["--exact", "price"][..],
        &["price", "cost"][..],
        &["--nocapture"][..],
    ] {
        let mut command = words(&["cargo", "test", "--workspace", "--"]);
        command.extend(tail.iter().map(|item| item.to_string()));
        let error = config.finish("rust", false, command).unwrap_err();
        assert!(
            error.to_string().contains("takes one test name"),
            "{error:#}"
        );
    }
}

#[test]
fn a_cargo_bench_becomes_a_mitts_bench_with_the_toolchain_wrapper() {
    let config = parse("[rust]\nrunner = \"mitts\"\n");
    let plan = |args: &[&str]| config.finish("rust", false, words(args)).unwrap();
    assert_eq!(
        plan(&["cargo", "bench", "--workspace"]),
        words(&["mitts", "bench", "--workspace"])
    );
    // The filter is already one name after the flags, as for `test`.
    assert_eq!(
        plan(&["cargo", "bench", "--workspace", "price"]),
        words(&["mitts", "bench", "--workspace", "price"])
    );
    assert_eq!(
        plan(&["cargo", "bench", "--workspace", "--", "price"]),
        words(&["mitts", "bench", "--workspace", "price"])
    );
    let pinned = parse("[rust]\nrunner = \"mitts\"\ntoolchain = \"1.97.1\"\n");
    assert_eq!(
        pinned
            .finish("rust", false, words(&["cargo", "bench", "--workspace"]))
            .unwrap(),
        words(&[
            "env",
            "RUSTUP_TOOLCHAIN=1.97.1",
            "mitts",
            "bench",
            "--workspace"
        ])
    );
}

#[test]
fn a_bench_argument_mitts_would_drop_is_refused() {
    let config = parse("[rust]\nrunner = \"mitts\"\n");
    for tail in [
        &["--exact", "price"][..],
        &["price", "cost"][..],
        &["--nocapture"][..],
    ] {
        let mut command = words(&["cargo", "bench", "--workspace", "--"]);
        command.extend(tail.iter().map(|item| item.to_string()));
        let error = config.finish("rust", false, command).unwrap_err();
        let text = format!("{error:#}");
        assert!(text.contains("takes one benchmark name"), "{text}");
        assert!(text.contains("[rust] runner = \"cargo\""), "{text}");
        assert!(text.contains("[commands.rust] bench"), "{text}");
    }
}

fn assert_refused_with_both_ways_out(error: &anyhow::Error) {
    let text = format!("{error:#}");
    assert!(text.contains("[rust] runner = \"mitts\""), "{text}");
    assert!(text.contains("use [rust] runner = \"cargo\""), "{text}");
    assert!(text.contains("[commands.rust]"), "{text}");
}

#[test]
fn a_planned_cargo_llvm_cov_is_refused_under_mitts() {
    let config = parse("[rust]\nrunner = \"mitts\"\n");
    let error = config
        .finish(
            "rust",
            false,
            words(&["cargo", "llvm-cov", "--no-report", "--lib"]),
        )
        .unwrap_err();
    assert_refused_with_both_ways_out(&error);
    assert!(error.to_string().contains("`cargo llvm-cov`"), "{error:#}");
}

#[test]
fn a_planned_cargo_fix_is_refused_under_mitts() {
    let config = parse("[rust]\nrunner = \"mitts\"\ntoolchain = \"1.97.1\"\n");
    for command in [
        &["cargo", "fix", "--allow-dirty"][..],
        &["cargo", "+nightly", "test"][..],
        &["cargo"][..],
        &["cargo", "run"][..],
    ] {
        let error = config.finish("rust", false, words(command)).unwrap_err();
        assert_refused_with_both_ways_out(&error);
    }
}

#[test]
fn under_cargo_every_subcommand_is_left_alone() {
    for config in [RunConfig::default(), parse("[rust]\nrunner = \"cargo\"\n")] {
        for command in [
            &["cargo", "llvm-cov", "--no-report", "--lib"][..],
            &["cargo", "fix", "--allow-dirty"][..],
            &["cargo", "bench", "--workspace", "price"][..],
            &["cargo", "test", "--workspace", "--", "a", "b"][..],
        ] {
            assert_eq!(
                config.finish("rust", false, words(command)).unwrap(),
                words(command)
            );
        }
    }
}

#[test]
fn a_project_command_runs_as_written_under_mitts() {
    let config = parse(
        "[rust]\nrunner = \"mitts\"\ntoolchain = \"1.97.1\"\n\
         [commands.rust]\nbench = [\"cargo\", \"bench\", \"--bench\", \"hot\", \"{filter}\"]\n",
    );
    let written = config
        .command_for("rust", VerifyKind::Bench, Some("price"))
        .unwrap()
        .unwrap();
    assert_eq!(
        config.finish("rust", true, written).unwrap(),
        words(&[
            "env",
            "RUSTUP_TOOLCHAIN=1.97.1",
            "cargo",
            "bench",
            "--bench",
            "hot",
            "price"
        ])
    );
}

#[test]
fn cargo_llvm_cov_and_cargo_fix_written_under_commands_rust_run_as_written_under_mitts() {
    let config = parse(
        "[rust]\nrunner = \"mitts\"\ntoolchain = \"1.97.1\"\n\
         [commands.rust]\n\
         test = [\"cargo\", \"llvm-cov\", \"--summary-only\", \"{filter}\"]\n\
         lint = [\"cargo\", \"fix\", \"--allow-dirty\"]\n\
         bench = [\"cargo\", \"bench\", \"--bench\", \"hot\", \"{filter}\"]\n",
    );
    for (kind, written) in [
        (
            VerifyKind::Test,
            &["cargo", "llvm-cov", "--summary-only", "price"][..],
        ),
        (VerifyKind::Lint, &["cargo", "fix", "--allow-dirty"][..]),
        (
            VerifyKind::Bench,
            &["cargo", "bench", "--bench", "hot", "price"][..],
        ),
    ] {
        assert!(config.has_command("rust", kind));
        let filter = (kind != VerifyKind::Lint).then_some("price");
        let command = config.command_for("rust", kind, filter).unwrap().unwrap();
        assert_eq!(command, words(written));
        let mut expected = words(&["env", "RUSTUP_TOOLCHAIN=1.97.1"]);
        expected.extend(command.clone());
        assert_eq!(config.finish("rust", true, command).unwrap(), expected);
    }
}

#[test]
fn coverage_is_refused_under_mitts_and_not_under_cargo() {
    let error = parse("[rust]\nrunner = \"mitts\"\n")
        .refuse_coverage_under_mitts()
        .unwrap_err();
    let text = error.to_string();
    assert!(text.contains("[rust] runner = \"cargo\""), "{text}");
    assert!(text.contains("code_coverage"), "{text}");
    assert!(!text.contains("[commands.rust]"), "{text}");
    for config in [RunConfig::default(), parse("[rust]\nrunner = \"cargo\"\n")] {
        config.refuse_coverage_under_mitts().unwrap();
    }
    // A wrong runner value is the existing error that names the key, not a coverage run.
    let error = parse("[rust]\nrunner = \"mits\"\n")
        .refuse_coverage_under_mitts()
        .unwrap_err();
    assert!(
        error.to_string().contains("\"mits\" is not a runner"),
        "{error:#}"
    );
}

#[test]
fn cargo_is_the_default_and_a_wrong_runner_is_named() {
    let planned = words(&["cargo", "test", "--workspace"]);
    for config in [RunConfig::default(), parse("[rust]\nrunner = \"cargo\"\n")] {
        assert_eq!(
            config.finish("rust", false, planned.clone()).unwrap(),
            planned
        );
    }
    let error = parse("[rust]\nrunner = \"mits\"\n")
        .finish("rust", false, planned)
        .unwrap_err();
    assert!(
        error.to_string().contains("\"mits\" is not a runner"),
        "{error:#}"
    );
}

#[test]
fn the_toolchain_is_set_for_rust_commands_only_and_a_custom_command_keeps_it() {
    let config = parse("[rust]\ntoolchain = \"1.97.1\"\n");
    assert_eq!(
        config
            .finish("rust", false, words(&["cargo", "test"]))
            .unwrap(),
        words(&["env", "RUSTUP_TOOLCHAIN=1.97.1", "cargo", "test"])
    );
    // The project's own command is run as written, under the toolchain it asked for.
    let both = parse("[rust]\ntoolchain = \"nightly\"\nrunner = \"mitts\"\n");
    assert_eq!(
        both.finish("rust", true, words(&["cargo", "test", "--", "x", "y"]))
            .unwrap(),
        words(&[
            "env",
            "RUSTUP_TOOLCHAIN=nightly",
            "cargo",
            "test",
            "--",
            "x",
            "y"
        ])
    );
    assert_eq!(
        config.finish("go", false, words(&["go", "test"])).unwrap(),
        words(&["go", "test"])
    );
    let error = parse("[rust]\ntoolchain = \"  \"\n")
        .finish("rust", false, words(&["cargo", "test"]))
        .unwrap_err();
    assert!(error.to_string().contains("toolchain"), "{error:#}");
}
