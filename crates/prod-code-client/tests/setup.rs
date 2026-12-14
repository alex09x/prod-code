/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::process::Command;

#[test]
fn setup_storage_is_an_absolute_remote_directory() {
    for (path, valid) in [
        ("build", false),
        ("/tmp/trial\n", false),
        ("/vol/build space", true),
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_prod-code"))
            .args(["setup", "--ssh", "test-box", "--storage", path, "--dry-run"])
            .output()
            .unwrap();
        assert_eq!(result.status.success(), valid, "{result:?}");
    }
}

#[cfg(unix)]
#[test]
fn setup_rejects_a_disconnect_and_a_busy_local_port() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let ssh = dir.path().join("ssh");
    std::fs::write(&ssh, "#!/bin/sh\necho called > marker\nexit 255\n").unwrap();
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let invoke = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_prod-code"))
            .current_dir(dir.path())
            .env("PATH", dir.path())
            .args(["setup", "--ssh", "build-box"])
            .args(args)
            .output()
            .unwrap()
    };
    let output = invoke(&["--local-port", &port]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("local port unavailable"));
    assert!(!dir.path().join("marker").exists());
    let output = invoke(&[]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("SSH ended"));
    assert!(dir.path().join("marker").exists());
}

#[test]
fn setup_dry_run_never_connects_and_refuses_options_as_aliases() {
    for alias in ["-V", "bad name", "alice@host", "host;echo", ""] {
        let result = Command::new(env!("CARGO_BIN_EXE_prod-code"))
            .args(["setup", "--dry-run", "--ssh", alias])
            .output()
            .unwrap();
        assert!(!result.status.success());
    }
    let output = Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .env("PATH", "")
        .args(["setup", "--ssh", "build-box", "--dry-run"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("build-box"));
}
