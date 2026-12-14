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
