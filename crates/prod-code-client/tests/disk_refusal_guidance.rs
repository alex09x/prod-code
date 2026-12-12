/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The CLI run from a git worktree copy, against a node whose disk guard refuses the command:
//! the node's text is kept and the caller is told what to do.

use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{ExecExit, ProdCodeCodec, SyncProbeResponse, SyncResponse, WireMessage};
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::net::TcpListener;
use tokio_util::codec::Framed;

const REFUSAL: &str =
    "refused: node build-node has only 42.3 GB free on /srv/workspaces/demo (95% full)";

/// A node that answers every command with the disk guard's refusal and counts the commands.
async fn refusing_node() -> (std::net::SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let commands = Arc::new(AtomicUsize::new(0));
    let seen = commands.clone();
    tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                return;
            };
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut framed = Framed::new(socket, ProdCodeCodec::new());
                while let Some(Ok(message)) = framed.next().await {
                    let answer = match message {
                        WireMessage::SyncProbeRequest(req) => {
                            WireMessage::SyncProbeResponse(SyncProbeResponse {
                                server_workspace_root: req.client_workspace_root,
                                seeded: false,
                                files_deleted: 0,
                                missing: vec![],
                            })
                        }
                        WireMessage::SyncRequest(req) => WireMessage::SyncResponse(SyncResponse {
                            server_workspace_root: req.client_workspace_root,
                            files_updated: 0,
                            files_deleted: 0,
                            bytes_transferred: 0,
                            duration_ms: 0,
                            workspace_was_fresh: false,
                            stale_paths: vec![],
                        }),
                        WireMessage::ExecRequest(_) => {
                            seen.fetch_add(1, Ordering::SeqCst);
                            WireMessage::ExecExit(ExecExit {
                                exit_code: None,
                                duration_ms: 0,
                                server_workspace_root: "/srv/workspaces/demo".into(),
                                timed_out: false,
                                error: Some(REFUSAL.into()),
                                usage: None,
                                platform: None,
                            })
                        }
                        // Disconnect and status messages need no answer.
                        _ => continue,
                    };
                    if framed.send(answer).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (address, commands)
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.name=demo", "-c", "user.email=demo@example.com"])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A linked git worktree of a small Rust project, and a home directory of its own.
fn worktree_copy(base: &Path) -> (PathBuf, PathBuf) {
    let main = base.join("main");
    std::fs::create_dir_all(main.join("src")).unwrap();
    std::fs::write(
        main.join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(main.join("src/lib.rs"), "pub fn f() {}\n").unwrap();
    git(&main, &["init", "-q", "-b", "main"]);
    git(&main, &["add", "."]);
    git(&main, &["commit", "-q", "-m", "init"]);
    let copy = base.join("copy");
    git(&main, &["worktree", "add", "-q", copy.to_str().unwrap()]);
    let home = base.join("home");
    std::fs::create_dir_all(&home).unwrap();
    (copy, home)
}

/// Runs the CLI in the worktree copy and returns what it printed on stderr.
async fn stderr_of(args: &[&str]) -> (String, Arc<AtomicUsize>) {
    let base = tempfile::tempdir().unwrap();
    let (copy, home) = worktree_copy(base.path());
    let (address, commands) = refusing_node().await;
    let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .current_dir(&copy)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .arg(args[0])
        .args(["--remote", &address.to_string(), "--timeout-secs", "20"])
        .args(&args[1..])
        .kill_on_drop(true)
        .output()
        .await
        .unwrap();
    assert!(!out.status.success(), "a refused command must fail");
    (String::from_utf8(out.stderr).unwrap(), commands)
}

fn assert_refusal_then_guidance(stderr: &str) {
    let at = stderr
        .find(REFUSAL)
        .unwrap_or_else(|| panic!("the node's text is kept unchanged: {stderr}"));
    let after = &stderr[at + REFUSAL.len()..];
    assert!(
        after.contains("Free workspace disk space on that node and retry"),
        "guidance follows the refusal: {stderr}"
    );
    assert!(after.contains("Nothing was run"), "{stderr}");
    assert!(
        after.contains("less than 5 GB is free or more than 95%"),
        "{stderr}"
    );
    assert_eq!(
        stderr.matches("Free workspace disk space").count(),
        1,
        "{stderr}"
    );
}

#[tokio::test]
async fn exec_from_a_worktree_copy_tells_what_to_do_after_a_disk_refusal() {
    let (stderr, commands) = stderr_of(&["exec", "--", "mitts", "fmt"]).await;
    println!("{stderr}");
    assert_refusal_then_guidance(&stderr);
    assert_eq!(commands.load(Ordering::SeqCst), 1, "{stderr}");
}

#[tokio::test]
async fn test_from_a_worktree_copy_tells_what_to_do_after_a_disk_refusal() {
    let (stderr, commands) = stderr_of(&["test"]).await;
    println!("{stderr}");
    assert_refusal_then_guidance(&stderr);
    assert_eq!(commands.load(Ordering::SeqCst), 1, "{stderr}");
}
