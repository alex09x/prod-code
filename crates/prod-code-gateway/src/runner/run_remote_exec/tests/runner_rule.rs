/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A RemoteExec Rust built-in runs under the shared runner rule: Mitts by default, Cargo only
//! with `[rust] runner = "cargo"` in the nearest `prod-code.toml`, a refusal with no process
//! otherwise. A custom command is never rewritten.

use super::{request, run};
use prod_code_protocol::{
    RemoteExecCommand, RemoteExecFormat, RemoteExecLanguage, RemoteExecRequest,
};
use std::os::unix::fs::PermissionsExt;

/// A directory with a `mitts` and a `cargo` that print their name and arguments.
fn fake_bin() -> tempfile::TempDir {
    let bin = tempfile::tempdir().unwrap();
    for name in ["mitts", "cargo"] {
        let path = bin.path().join(name);
        std::fs::write(&path, format!("#!/bin/sh\necho \"{name} $*\"\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    bin
}

fn rust(
    bin: &tempfile::TempDir,
    command: RemoteExecCommand,
    args: &[&str],
    subdir: Option<&str>,
) -> RemoteExecRequest {
    let mut req = request("", args);
    req.language = RemoteExecLanguage::Rust;
    req.command = command;
    req.subdir = subdir.map(str::to_string);
    req.env = vec![(
        "PATH".to_string(),
        bin.path().to_string_lossy().into_owned(),
    )];
    req
}

const CARGO: &str = "[rust]\nrunner = \"cargo\"\n";

#[tokio::test]
async fn a_rust_check_runs_mitts_unless_the_workspace_asks_for_cargo() {
    let bin = fake_bin();
    let run_default = run(rust(&bin, RemoteExecCommand::Check, &[], None), &[], true).await;
    assert_eq!(
        run_default.output(false).trim(),
        "mitts check --workspace --all-targets"
    );
    let run_cargo = run(
        rust(&bin, RemoteExecCommand::Check, &[], None),
        &[("prod-code.toml", CARGO)],
        true,
    )
    .await;
    assert_eq!(
        run_cargo.output(false).trim(),
        "cargo check --workspace --all-targets"
    );
}

#[tokio::test]
async fn a_nested_project_file_decides_the_runner_inside_it() {
    let bin = fake_bin();
    let files = [("nested/prod-code.toml", CARGO), ("nested/src/lib.rs", "")];
    let nested = run(
        rust(&bin, RemoteExecCommand::Check, &[], Some("nested")),
        &files,
        true,
    )
    .await;
    assert!(nested.output(false).starts_with("cargo check"));
    let outside = run(
        rust(&bin, RemoteExecCommand::Check, &[], None),
        &files,
        true,
    )
    .await;
    assert!(outside.output(false).starts_with("mitts check"));
    // The workspace file applies to a project that has none of its own.
    let inherits = run(
        rust(&bin, RemoteExecCommand::Check, &[], Some("plain")),
        &[("prod-code.toml", CARGO), ("plain/src/lib.rs", "")],
        true,
    )
    .await;
    assert!(inherits.output(false).starts_with("cargo check"));
}

#[tokio::test]
async fn an_invalid_runner_or_a_test_mitts_cannot_take_starts_nothing() {
    let bin = fake_bin();
    let marker = bin.path().join("started");
    for name in ["mitts", "cargo"] {
        let path = bin.path().join(name);
        std::fs::write(&path, format!("#!/bin/sh\ntouch {}\n", marker.display())).unwrap();
    }
    let invalid = run(
        rust(&bin, RemoteExecCommand::Check, &[], None),
        &[("prod-code.toml", "[rust]\nrunner = \"other\"\n")],
        true,
    )
    .await;
    let error = invalid.result().error.clone().unwrap_or_default();
    assert!(error.contains("[rust] runner"), "{error}");
    assert_eq!(invalid.result().exit_code, None);
    assert_eq!(invalid.frames(), 1);

    let two = run(
        rust(&bin, RemoteExecCommand::Test, &["--", "one", "two"], None),
        &[],
        true,
    )
    .await;
    let error = two.result().error.clone().unwrap_or_default();
    assert!(error.contains("[rust] runner = \"cargo\""), "{error}");
    assert_eq!(two.result().exit_code, None);
    assert_eq!(two.frames(), 1);
    assert!(!marker.exists(), "no process was started");
}

#[tokio::test]
async fn a_custom_command_and_the_json_formats_follow_the_rule() {
    let bin = fake_bin();
    for toml in [CARGO, ""] {
        let mut custom = rust(
            &bin,
            RemoteExecCommand::Custom("cargo check -p one".to_string()),
            &[],
            None,
        );
        custom.format = RemoteExecFormat::Raw;
        let ran = run(custom, &[("prod-code.toml", toml)], true).await;
        assert_eq!(ran.output(false).trim(), "cargo check -p one", "{toml:?}");
    }
    let mut json = rust(&bin, RemoteExecCommand::Lint, &[], None);
    json.format = RemoteExecFormat::Json;
    let dir = tempfile::tempdir().unwrap();
    let argv =
        crate::runner::remote_exec_argv::remote_exec_argv(&json, dir.path(), dir.path()).unwrap();
    assert_eq!(
        argv.join(" "),
        "mitts clippy --workspace --all-targets --message-format=json"
    );
    json.command = RemoteExecCommand::Test;
    let argv =
        crate::runner::remote_exec_argv::remote_exec_argv(&json, dir.path(), dir.path()).unwrap();
    assert_eq!(
        argv.join(" "),
        "mitts test --workspace --message-format=json"
    );
}
