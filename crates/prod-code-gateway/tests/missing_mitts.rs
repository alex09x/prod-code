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

//! A Rust check planned for Mitts, on a build node without `mitts`, through the real
//! `prod-code-server` binary: only that binary starts commands through its exec shim, which
//! exits 127 when it cannot start `mitts`, as `env` does in the `[rust] toolchain` form. The
//! caller gets the hint to install Mitts or opt into Cargo, with the command that was sent, and
//! no Cargo command runs instead.

use futures_util::{SinkExt, StreamExt};
use prod_code_mcp::verify::{VerifyKind, run_verify};
use prod_code_protocol::{ProdCodeCodec, WireMessage};
use std::net::{SocketAddr, TcpListener};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tokio_util::codec::Framed;

const SERVER: &str = env!("CARGO_BIN_EXE_prod-code-server");

struct Gateway {
    child: Child,
    addr: SocketAddr,
    log: PathBuf,
}

impl Gateway {
    /// The real server with `path` as its whole PATH and no HOME, so that it adds no
    /// directories of its own to a command's PATH.
    async fn start(storage: &Path, path: &Path, log: PathBuf) -> Self {
        let addr = TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .expect("reserve a port");
        let mut command = Command::new(SERVER);
        command
            .args([
                "--bind",
                &addr.to_string(),
                "--advertise",
                &addr.to_string(),
            ])
            .arg("--storage")
            .arg(storage)
            .args(["--idle-evict-secs", "0", "--prune-worktree-days", "0"])
            .args(["--prune-below-free-percent", "0"])
            .env("PATH", path)
            .env_remove("HOME")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(std::fs::File::create(&log).unwrap()));
        for variable in [
            "PROD_CODE_BIND",
            "PROD_CODE_STORAGE",
            "PROD_CODE_SHADOW_DIR",
            "PROD_CODE_PEERS",
            "PROD_CODE_ADVERTISE",
            "PROD_CODE_AUTH_TOKEN",
            "PROD_CODE_AUTH_TOKEN_FILE",
            "PROD_CODE_ENGINES",
            "RUSTUP_TOOLCHAIN",
        ] {
            command.env_remove(variable);
        }
        let mut gateway = Self {
            child: command.spawn().expect("start prod-code-server"),
            addr,
            log,
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        while !gateway.ready().await {
            if let Some(status) = gateway.child.try_wait().unwrap() {
                panic!("gateway exited with {status}: {}", gateway.log());
            }
            assert!(
                Instant::now() < deadline,
                "gateway not ready: {}",
                gateway.log()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        gateway
    }

    async fn ready(&self) -> bool {
        let Ok(stream) = tokio::net::TcpStream::connect(self.addr).await else {
            return false;
        };
        let mut framed = Framed::new(stream, ProdCodeCodec::new());
        if framed.send(WireMessage::StatusRequest).await.is_err() {
            return false;
        }
        matches!(
            tokio::time::timeout(Duration::from_secs(5), framed.next()).await,
            Ok(Some(Ok(WireMessage::StatusResponse(_))))
        )
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn executable(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The gateway's PATH: `sh`, `env` and `git` from the test's own PATH, a fake `cargo` that
/// leaves `mark` when it runs, and no `mitts`.
fn gateway_path(bin: &Path, mark: &Path) {
    let own = std::env::var_os("PATH").unwrap_or_default();
    for tool in ["sh", "env", "git"] {
        if let Some(found) = std::env::split_paths(&own)
            .map(|dir| dir.join(tool))
            .find(|p| p.is_file())
        {
            std::os::unix::fs::symlink(found, bin.join(tool)).unwrap();
        }
    }
    let script = format!("#!/bin/sh\necho \"$@\" >> '{}'\nexit 0\n", mark.display());
    executable(&bin.join("cargo"), &script);
    assert!(!bin.join("mitts").exists());
}

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

async fn check_error(gateway: &Gateway, root: &Path, config: &str) -> String {
    std::fs::write(root.join("prod-code.toml"), config).unwrap();
    git(root, &["add", "-A"]);
    let err = run_verify(gateway.addr, root, None, VerifyKind::Check, None, 120)
        .await
        .expect_err("a check without mitts on the node fails to start");
    let text = format!("{err:#}");
    assert!(
        text.contains("Mitts must be installed on the build node"),
        "{text}\n{}",
        gateway.log()
    );
    assert!(text.contains("`[rust] runner = \"cargo\"`"), "{text}");
    assert!(text.contains("prod-code.toml"), "{text}");
    assert!(
        err.to_string()
            .starts_with("remote check failed to start: "),
        "{err}"
    );
    text
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_check_planned_for_mitts_on_a_node_without_it_names_the_fix() {
    let temp = tempfile::tempdir().unwrap();
    let bin = temp.path().join("bin");
    let storage = temp.path().join("storage");
    let root = temp.path().join("project");
    let mark = temp.path().join("cargo-ran");
    for dir in [&bin, &storage, &root.join("src")] {
        std::fs::create_dir_all(dir).unwrap();
    }
    gateway_path(&bin, &mark);
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(root.join("src/lib.rs"), "pub fn probe() {}\n").unwrap();
    git(&root, &["init", "-q"]);
    let gateway = Gateway::start(&storage, &bin, temp.path().join("gateway.log")).await;

    let plain = check_error(&gateway, &root, "[rust]\nrunner = \"mitts\"\n").await;
    assert!(plain.contains("command: mitts check"), "{plain}");

    let pinned = "[rust]\nrunner = \"mitts\"\ntoolchain = \"stable\"\n";
    let wrapped = check_error(&gateway, &root, pinned).await;
    assert!(
        wrapped.contains("command: env RUSTUP_TOOLCHAIN=stable mitts check"),
        "{wrapped}"
    );

    assert!(
        !mark.exists(),
        "cargo ran: {}",
        std::fs::read_to_string(&mark).unwrap_or_default()
    );
}
