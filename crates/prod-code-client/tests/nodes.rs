/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

#![cfg(unix)]
use std::process::Command;

#[test]
fn listing_workers_when_the_reader_exits_is_not_an_error() {
    use std::os::unix::fs::PermissionsExt;

    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join(".prod-code/nodes");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    for workers in [
        "[]",
        r#"[{"id":20000,"name":"box","ssh":"box","port":9400,"engines":[]}]"#,
    ] {
        std::fs::write(dir.join("workers.json"), workers).unwrap();
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let out = Command::new(env!("CARGO_BIN_EXE_prod-code"))
            .env("HOME", home.path())
            .args(["node", "list"])
            .stdout(writer)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(!String::from_utf8_lossy(&out.stderr).contains("panicked"));
    }
}

#[test]
fn cluster_listing_accepts_a_closed_pipe() {
    let home = tempfile::tempdir().unwrap();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let out = Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .current_dir(home.path())
        .env("HOME", home.path())
        .args(["--remote", "127.0.0.1:9", "cluster"])
        .stdout(writer)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn node_config_preview_preserves_settings() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path();
    std::fs::create_dir_all(path.join(".prod-code/nodes")).unwrap();
    std::fs::write(
        path.join(".prod-code/nodes/workers.json"),
        r#"[{"id":20000,"name":"box","ssh":"box","port":9400,"engines":[]}]"#,
    )
    .unwrap();
    let other = path.join(".claude.json");
    std::fs::write(&other, "unchanged").unwrap();
    for name in ["claude", "qwen", "antigravity", "vscode", "zed", "codex"] {
        let output = Command::new(env!("CARGO_BIN_EXE_prod-code"))
            .current_dir(path)
            .env("HOME", path)
            .args(["node", "config", name, "--node", "box"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains("PROD_CODE_NODE") && text.contains("box"));
        if name != "codex" {
            serde_json::from_str::<serde_json::Value>(&text).unwrap();
        }
    }
    assert_eq!(std::fs::read_to_string(other).unwrap(), "unchanged");
}

#[test]
fn node_missing_registration_never_runs_on_the_default_endpoint() {
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .env("PROD_CODE_REMOTE", "127.0.0.1:9")
        .env("HOME", dir.path())
        .env("PROD_CODE_NODE", "unregistered")
        .arg("status")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown registered worker"));
}

/// A socket's path has a fixed maximum. The command says so before it registers anything; it
/// named a log file without a reason.
#[test]
fn a_home_too_long_for_a_socket_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("h".repeat(100));
    std::fs::create_dir(&home).unwrap();
    for args in [vec!["add", "--local"], vec!["start"], vec!["serve"]] {
        let out = Command::new(env!("CARGO_BIN_EXE_prod-code"))
            .env("HOME", &home)
            .arg("node")
            .args(args)
            .output()
            .unwrap();
        assert!(!out.status.success());
        let error = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(
            error.contains("HOME is too long for a Unix socket"),
            "{error}"
        );
    }
    assert!(!home.join(".prod-code").exists());
}

#[test]
fn node_registration_is_explicit() {
    let dir = tempfile::tempdir().unwrap();
    for args in [
        vec!["add"],
        vec!["add", "--ssh", "-oProxyCommand"],
        vec!["add", "--local", "--ssh", "box"],
        vec!["add", "--ssh", "local"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_prod-code"))
            .env("HOME", dir.path())
            .arg("node")
            .args(args)
            .output()
            .unwrap();
        assert!(!out.status.success());
    }
    assert!(!dir.path().join(".prod-code/nodes/workers.json").exists());
    let out = Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .env("HOME", dir.path())
        .args(["node", "list"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("No registered workers"));
}
