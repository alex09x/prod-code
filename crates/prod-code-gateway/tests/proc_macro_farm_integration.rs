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

use prod_code_engine_rust::proc_macro_farm::{ProcMacroWorkerFarm, prepare_sandboxed_srv};
use prod_code_engine_rust::{ProcMacroServerKind, ProdCodeConfig, RustEngine};
use std::path::PathBuf;
use std::sync::Arc;

#[test]
fn test_proc_macro_farm_shared_concurrency_and_permit_lifecycle() {
    let farm = Arc::new(ProcMacroWorkerFarm::new(10));
    assert_eq!(farm.capacity(), 10);
    assert_eq!(farm.active_workers(), 0);
    assert_eq!(farm.active_workspaces(), 0);

    let ws1 = PathBuf::from("/tmp/repo1");
    let ws2 = PathBuf::from("/tmp/repo2");
    let ws3 = PathBuf::from("/tmp/repo3");

    // Workspaces 1..5 request 2 workers each
    let (w1, permit1) = farm.allocate_workers(&ws1, 2);
    assert_eq!(w1, 2);
    assert_eq!(permit1.worker_count(), 2);
    assert_eq!(farm.active_workers(), 2);
    assert_eq!(farm.active_workspaces(), 1);

    let (w2, permit2) = farm.allocate_workers(&ws2, 2);
    assert_eq!(w2, 2);
    assert_eq!(permit2.worker_count(), 2);
    assert_eq!(farm.active_workers(), 4);
    assert_eq!(farm.active_workspaces(), 2);

    let (w3, permit3) = farm.allocate_workers(&ws3, 2);
    assert_eq!(w3, 2);
    assert_eq!(permit3.worker_count(), 2);
    assert_eq!(farm.active_workers(), 6);
    assert_eq!(farm.active_workspaces(), 3);

    let ws4 = PathBuf::from("/tmp/repo4");
    let (w4, permit4) = farm.allocate_workers(&ws4, 2);
    assert_eq!(w4, 2);
    assert_eq!(permit4.worker_count(), 2);
    assert_eq!(farm.active_workers(), 8);
    assert_eq!(farm.active_workspaces(), 4);

    let ws5 = PathBuf::from("/tmp/repo5");
    let (w5, permit5) = farm.allocate_workers(&ws5, 2);
    assert_eq!(w5, 2);
    assert_eq!(permit5.worker_count(), 2);
    assert_eq!(farm.active_workers(), 10);
    assert_eq!(farm.active_workspaces(), 5);

    // Workspace 6 requests workers when farm is full: must be rejected with 0 workers
    let ws6 = PathBuf::from("/tmp/repo6");
    let (w6, permit6) = farm.allocate_workers(&ws6, 2);
    assert_eq!(w6, 0, "Must be rejected when farm is at full capacity");
    assert_eq!(permit6.worker_count(), 0);
    assert_eq!(
        farm.active_workers(),
        10,
        "Total active workers must not exceed capacity"
    );
    assert_eq!(farm.active_workspaces(), 5);

    // When Workspace 1 finishes / is evicted, its 2 workers are returned
    drop(permit1);
    assert_eq!(farm.active_workers(), 8);
    assert_eq!(farm.active_workspaces(), 4);

    // Workspace 6 can now allocate workers freed by Workspace 1
    let (w6_retry, permit6_retry) = farm.allocate_workers(&ws6, 2);
    assert_eq!(w6_retry, 2);
    assert_eq!(farm.active_workers(), 10);
    assert_eq!(farm.active_workspaces(), 5);

    drop(permit2);
    drop(permit3);
    drop(permit4);
    drop(permit5);
    drop(permit6);
    drop(permit6_retry);
    assert_eq!(farm.active_workers(), 0);
    assert_eq!(farm.active_workspaces(), 0);
}

#[test]
fn test_proc_macro_sandboxed_wrapper_execution_and_secret_scrubbing() {
    let temp = tempfile::tempdir().unwrap();
    let mock_proc_macro_srv = temp.path().join("mock-proc-macro-srv.sh");
    std::fs::write(
        &mock_proc_macro_srv,
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then
    echo "rust-analyzer-proc-macro-srv 1.95.0-mock"
    exit 0
fi

echo "AUTH_TOKEN='$PROD_CODE_AUTH_TOKEN'"
echo "AUTH_FILE='$PROD_CODE_AUTH_TOKEN_FILE'"
echo "TOKEN='$PROD_CODE_TOKEN'"
echo "SECRET='$PROD_CODE_SECRET'"
echo "TLS_KEY='$PROD_CODE_TLS_KEY'"
echo "AWS='$AWS_SECRET_ACCESS_KEY'"
echo "GITHUB='$GITHUB_TOKEN'"
echo "SSH='$SSH_AUTH_SOCK'"
echo "INTERNAL='$RUST_ANALYZER_INTERNALS_DO_NOT_USE'"
echo "TMPDIR='$TMPDIR'"
"#,
    )
    .unwrap();

    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(&mock_proc_macro_srv)
        .unwrap()
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&mock_proc_macro_srv, perms).unwrap();

    let wrapper_path = prepare_sandboxed_srv(&mock_proc_macro_srv, 2048).unwrap();
    assert!(wrapper_path.exists());

    // 1. Verify --version returns expected version string
    let out = std::process::Command::new(&wrapper_path)
        .arg("--version")
        .output()
        .unwrap();
    if cfg!(target_os = "macos")
        && !std::process::Command::new("/bin/sh")
            .args(["-c", "ulimit -v 2097152"])
            .output()
            .unwrap()
            .status
            .success()
    {
        assert_eq!(out.status.code(), Some(125));
        assert!(out.stdout.is_empty());
        assert_eq!(
            String::from_utf8_lossy(&out.stderr).trim(),
            "FATAL: prod-code sandbox failed to enforce virtual memory limit (2097152 KB)"
        );
        std::fs::remove_file(wrapper_path).unwrap();
        return;
    }
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("rust-analyzer-proc-macro-srv 1.95.0-mock"));

    // 2. Verify sensitive credentials are scrubbed from environment
    let out = std::process::Command::new(&wrapper_path)
        .env("PROD_CODE_AUTH_TOKEN", "prod-cluster-auth-token-999")
        .env("PROD_CODE_AUTH_TOKEN_FILE", "/etc/prod-code/auth.key")
        .env("PROD_CODE_TOKEN", "prod-token-12345")
        .env("PROD_CODE_SECRET", "super-secret-hex")
        .env("PROD_CODE_TLS_KEY", "mTLS-private-key-material")
        .env("AWS_SECRET_ACCESS_KEY", "aws-secret-access-key")
        .env("GITHUB_TOKEN", "ghp_1234567890abcdef")
        .env("SSH_AUTH_SOCK", "/tmp/ssh-agent.sock")
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);

    assert!(
        stdout.contains("AUTH_TOKEN=''"),
        "PROD_CODE_AUTH_TOKEN must be scrubbed: {stdout}"
    );
    assert!(
        stdout.contains("AUTH_FILE=''"),
        "PROD_CODE_AUTH_TOKEN_FILE must be scrubbed: {stdout}"
    );
    assert!(
        stdout.contains("TOKEN=''"),
        "PROD_CODE_TOKEN must be scrubbed: {stdout}"
    );
    assert!(
        stdout.contains("SECRET=''"),
        "PROD_CODE_SECRET must be scrubbed: {stdout}"
    );
    assert!(
        stdout.contains("TLS_KEY=''"),
        "PROD_CODE_TLS_KEY must be scrubbed: {stdout}"
    );
    assert!(
        stdout.contains("AWS=''"),
        "AWS_SECRET_ACCESS_KEY must be scrubbed: {stdout}"
    );
    assert!(
        stdout.contains("GITHUB=''"),
        "GITHUB_TOKEN must be scrubbed: {stdout}"
    );
    assert!(
        stdout.contains("SSH=''"),
        "SSH_AUTH_SOCK must be scrubbed: {stdout}"
    );
    assert!(
        stdout.contains("INTERNAL='this is unstable'"),
        "Internal authorization must be set: {stdout}"
    );
    assert!(
        stdout.contains("/scratch"),
        "Isolated scratch dir must be set: {stdout}"
    );
}

#[test]
fn test_proc_macro_config_options_parsing() {
    let toml = r#"
[rust]
build_scripts = true
proc_macro_srv = "sandboxed"
proc_macro_workers = 4
proc_macro_memory_limit_mb = 1024
"#;
    let config: ProdCodeConfig = toml::from_str(toml).unwrap();
    assert!(config.rust.build_scripts);
    assert_eq!(config.rust.proc_macro_srv, ProcMacroServerKind::Sandboxed);
    assert_eq!(config.rust.proc_macro_workers, Some(4));
    assert_eq!(config.rust.proc_macro_memory_limit_mb, Some(1024));
}

#[test]
fn test_rust_engine_load_with_sandboxed_proc_macro_farm() {
    let temp = tempfile::tempdir().unwrap();
    let src_dir = temp.path().join("src");
    std::fs::create_dir_all(&src_dir).unwrap();

    std::fs::write(
        temp.path().join("Cargo.toml"),
        r#"[package]
name = "farm-fixture"
version = "0.1.0"
edition = "2021"
"#,
    )
    .unwrap();

    std::fs::write(
        temp.path().join("prod-code.toml"),
        r#"[rust]
build_scripts = true
proc_macro_srv = "sandboxed"
proc_macro_workers = 2
proc_macro_memory_limit_mb = 2048
"#,
    )
    .unwrap();

    let lib_rs = src_dir.join("lib.rs");
    std::fs::write(
        &lib_rs,
        r#"#[derive(Debug, Clone, Default)]
pub struct WorkerItem {
    pub id: u64,
    pub name: String,
}

impl WorkerItem {
    pub fn new(id: u64, name: &str) -> Self {
        Self { id, name: name.to_string() }
    }
}
"#,
    )
    .unwrap();

    let engine = RustEngine::load(temp.path()).expect("Must load workspace with sandboxed farm");

    let metrics = RustEngine::proc_macro_farm_metrics();
    assert!(
        metrics.active_workers >= 1,
        "Farm must track active worker allocation"
    );
    assert!(
        metrics.active_workspaces >= 1,
        "Farm must track active workspace"
    );

    let syms = engine
        .document_symbols(&lib_rs)
        .expect("Must get document symbols");
    assert!(syms.iter().any(|s| s.name == "WorkerItem"));
    assert!(syms.iter().any(|s| s.name == "new"));

    let hover = engine
        .hover(&lib_rs, 2, 12)
        .expect("Hover query must succeed");
    assert!(hover.is_some(), "Must resolve hover for WorkerItem");

    drop(engine);
}
