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
use std::os::unix::fs::PermissionsExt;

fn argv(words: &str) -> Vec<String> {
    words.split_whitespace().map(str::to_string).collect()
}

fn not_found() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::NotFound, "No such file or directory")
}

/// A directory holding an executable `mitts`.
fn with_mitts() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let mitts = dir.path().join("mitts");
    std::fs::write(&mitts, "#!/bin/sh\nexit 127\n").unwrap();
    std::fs::set_permissions(&mitts, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

fn hint(message: Option<String>) -> String {
    let message = message.expect("the missing-mitts hint");
    assert!(message.contains("Mitts must be installed on the build node"));
    assert!(message.contains("`[rust] runner = \"cargo\"`"));
    assert!(message.contains("prod-code.toml"));
    message
}

#[test]
fn a_missing_mitts_is_reported_for_both_forms_and_a_spawn_error() {
    let empty = tempfile::tempdir().unwrap();
    let path = empty.path().as_os_str();
    let plain = argv("mitts check --workspace --all-targets");
    let wrapped = argv("env RUSTUP_TOOLCHAIN=stable mitts check --workspace");
    hint(missing_mitts(&plain, Start::Exit(Some(127)), Some(path)));
    hint(missing_mitts(&wrapped, Start::Exit(Some(127)), Some(path)));
    hint(missing_mitts(
        &plain,
        Start::SpawnError(&not_found()),
        Some(path),
    ));
    // A missing or empty PATH holds no `mitts`.
    hint(missing_mitts(&plain, Start::Exit(Some(127)), None));
    hint(missing_mitts(
        &plain,
        Start::Exit(Some(127)),
        Some(OsStr::new("")),
    ));
}

#[test]
fn a_mitts_on_the_path_that_exits_127_keeps_its_result() {
    let dir = with_mitts();
    let path = std::env::join_paths([Path::new("/nonexistent-dir"), dir.path()]).unwrap();
    for words in [
        "mitts check --workspace",
        "env RUSTUP_TOOLCHAIN=stable mitts check --workspace",
    ] {
        assert_eq!(
            missing_mitts(&argv(words), Start::Exit(Some(127)), Some(&path)),
            None,
            "{words}"
        );
    }
}

#[test]
fn other_statuses_and_programs_keep_their_result() {
    let empty = tempfile::tempdir().unwrap();
    let path = Some(empty.path().as_os_str());
    let mitts = argv("mitts check");
    for code in [Some(0), Some(1), Some(101), Some(126), None] {
        assert_eq!(missing_mitts(&mitts, Start::Exit(code), path), None);
    }
    let denied = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
    assert_eq!(
        missing_mitts(&mitts, Start::SpawnError(&denied), path),
        None
    );
    for words in [
        "env RUSTUP_TOOLCHAIN=stable cargo check",
        "cargo check",
        "sh -c exit",
        "env -- mitts check",
        "/usr/bin/mitts check",
        "env",
    ] {
        assert_eq!(
            missing_mitts(&argv(words), Start::Exit(Some(127)), path),
            None,
            "{words}"
        );
    }
    assert_eq!(missing_mitts(&argv(""), Start::Exit(Some(127)), path), None);
}

#[test]
fn a_path_set_by_an_env_argument_is_the_one_searched() {
    let dir = with_mitts();
    let empty = tempfile::tempdir().unwrap();
    let found = format!("PATH={}", dir.path().display());
    let missing = format!("PATH={}", empty.path().display());
    let run = |path_arg: &str, given: &Path| {
        let argv = vec![
            "env".to_string(),
            path_arg.to_string(),
            "mitts".to_string(),
            "check".to_string(),
        ];
        missing_mitts(&argv, Start::Exit(Some(127)), Some(given.as_os_str()))
    };
    assert_eq!(run(&found, empty.path()), None);
    hint(run(&missing, dir.path()));
}

#[test]
fn relative_entries_and_non_executables_do_not_count() {
    let dir = tempfile::tempdir().unwrap();
    let mitts = dir.path().join("mitts");
    std::fs::write(&mitts, "").unwrap();
    std::fs::set_permissions(&mitts, std::fs::Permissions::from_mode(0o644)).unwrap();
    let argv = argv("mitts check");
    hint(missing_mitts(
        &argv,
        Start::Exit(Some(127)),
        Some(dir.path().as_os_str()),
    ));
    let sub = dir.path().join("bin");
    std::fs::create_dir(&sub).unwrap();
    hint(missing_mitts(
        &argv,
        Start::Exit(Some(127)),
        Some(OsStr::new("bin:.")),
    ));
    // A symlink to an executable is followed.
    let target = with_mitts();
    std::os::unix::fs::symlink(target.path().join("mitts"), sub.join("mitts")).unwrap();
    assert_eq!(
        missing_mitts(&argv, Start::Exit(Some(127)), Some(sub.as_os_str())),
        None
    );
}

#[test]
fn the_spawn_error_of_another_program_keeps_its_text() {
    let empty = tempfile::tempdir().unwrap();
    let path = Some(empty.path().as_os_str());
    let run_dir = Path::new("/tmp");
    let err = not_found();
    assert_eq!(
        spawn_error(run_dir, &argv("cargo check"), path, &err),
        format!("failed to start cargo: {err}")
    );
    assert_eq!(
        spawn_error(run_dir, &argv("mitts check"), path, &err),
        MISSING_MITTS
    );
}

#[test]
fn the_path_given_is_read_from_the_command_or_the_env() {
    let mut cmd = std::process::Command::new("mitts");
    cmd.env("PATH", "/only/here");
    assert_eq!(command_path(&cmd), Some(OsString::from("/only/here")));
    cmd.env_remove("PATH");
    assert_eq!(command_path(&cmd), None);
    let plain = std::process::Command::new("mitts");
    assert_eq!(command_path(&plain), std::env::var_os("PATH"));
    let env = vec![("PATH".to_string(), "/job/bin".to_string())];
    assert_eq!(env_path(&env), Some(OsString::from("/job/bin")));
    assert_eq!(env_path(&[]), std::env::var_os("PATH"));
}

#[test]
fn after_exit_sets_the_error_only_on_a_clean_ending() {
    let empty = tempfile::tempdir().unwrap();
    let path = Some(empty.path().as_os_str());
    let mitts = argv("mitts check");
    let mut error = None;
    after_exit(&mitts, Some(127), true, &mut error, path);
    assert_eq!(error, None, "timed out");
    let mut error = Some("exec shim failed".to_string());
    after_exit(&mitts, Some(127), false, &mut error, path);
    assert_eq!(error.as_deref(), Some("exec shim failed"));
    let mut error = None;
    after_exit(&mitts, Some(127), false, &mut error, path);
    assert_eq!(error.as_deref(), Some(MISSING_MITTS));
}
