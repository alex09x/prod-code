/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A Rust submodule added to a running workspace resolves in the files that use it (#2117).
//!
//! The gateway built from this revision runs the real Rust analyzer (ridx). Each sequence adds
//! `added.rs` to a module, declares it in the parent with a new struct, and uses both from two
//! sibling files, through the same sync path an agent's calls take. The axes: the new file and
//! the parent edit in one sync batch or in two (either order); the module inside the crate
//! directory or reached through `#[path]` from outside it; the edits synced after the index is
//! ready (diagnostics right away, or after `code_test` as in the report) or while it is still
//! being built. Every report must be linked to the crate and free of name-resolution errors,
//! and cargo must compile the same state. A misspelled `use` is still a plain error.
//!
//! Of the 18 sequences, the 12 that add the module inside the crate directory, or outside it in
//! one sync batch, are clean everywhere and guard against regressions. The six that add a module
//! outside the crate directory in two batches reproduce #2117: the parent's `mod` edit first, on
//! every machine; the new file first, on the hosted CI runner (not on the Linux build node).
//! They are kept, strict and ignored, in their own test until the analyzer is fixed.

#[path = "new_rust_submodule/fixture.rs"]
mod fixture;

use fixture::{ADDED, LEFT_EDITED, PARENT_EDITED, Place, RIGHT_EDITED, checkout, problems, write};
use prod_code_mcp::diagnostics::diagnostics;
use std::net::SocketAddr;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Gateway {
    child: Child,
    addr: SocketAddr,
    _storage: tempfile::TempDir,
}

impl Gateway {
    /// The server binary of this revision with the Rust Intelligence server, as nodes run it.
    fn start() -> Self {
        let storage = tempfile::tempdir().expect("storage dir");
        let mut child = Command::new(env!("CARGO_BIN_EXE_prod-code-server"))
            .env("PROD_CODE_STORAGE", storage.path())
            .env("PROD_CODE_PEERS", "")
            .env("PROD_CODE_BIND", "127.0.0.1:0")
            .env("PROD_CODE_RUST_SERVER", "ridx")
            .env_remove("RUST_LOG")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the server binary starts");
        let stdout = child.stdout.take().expect("stdout is piped");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(stdout).lines() {
                let Ok(line) = line else { return };
                if let Some(rest) = line.split("listening on ").nth(1)
                    && let Ok(addr) = rest.trim().parse::<SocketAddr>()
                {
                    let _ = tx.send(addr);
                }
            }
        });
        // Owned before the address is read, so a gateway that never reports one is stopped.
        let mut gateway = Self {
            child,
            addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            _storage: storage,
        };
        gateway.addr = rx
            .recv_timeout(Duration::from_secs(60))
            .expect("the gateway reports its address within a minute");
        gateway
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        unsafe {
            libc::kill(self.child.id() as i32, libc::SIGTERM);
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Clone, Copy, Debug)]
enum Batches {
    OneBatch,
    NewFileThenParent,
    ParentThenNewFile,
}

#[derive(Clone, Copy, Debug)]
enum Timing {
    /// Index ready; the last batch is synced by the diagnostics call itself.
    Ready,
    /// Index ready; the last batch is synced by `code_test`, then diagnostics (the report).
    ReadyAfterTest,
    /// The edits are synced while the first index of the workspace is being built.
    WhileIndexing,
}

const TIMINGS: [Timing; 3] = [Timing::Ready, Timing::ReadyAfterTest, Timing::WhileIndexing];

async fn tool(addr: SocketAddr, root: &Path, name: &str, args: serde_json::Value) -> String {
    let result = prod_code_mcp::tools::execute_tool(addr, root, name, args)
        .await
        .unwrap_or_else(|e| panic!("{name}: {e:#}"));
    let text = serde_json::to_string(&result.content).unwrap();
    assert!(!result.is_error, "{name} failed: {text}");
    text
}

/// Syncs the checkout and asks for diagnostics; the answer itself is not judged.
async fn sync(addr: SocketAddr, root: &Path) {
    let _ = diagnostics(addr, root, Path::new("app/src/lib.rs")).await;
}

/// Runs one sequence on a fresh checkout and returns what went wrong in it.
async fn run(addr: SocketAddr, place: Place, batches: Batches, timing: Timing) -> Vec<String> {
    let (_dir, root) = checkout();
    let dir = place.dir();
    let (parent, added) = (format!("{dir}/mod.rs"), format!("{dir}/added.rs"));
    let (left, right) = (format!("{dir}/left.rs"), format!("{dir}/right.rs"));
    let warm_up = match timing {
        Timing::Ready | Timing::ReadyAfterTest => {
            // Ready: the base state answers linked and clean before anything is added.
            let base = diagnostics(addr, &root, Path::new(&left)).await;
            let base = problems(&left, &base);
            assert!(base.is_empty(), "the base state is clean: {base:?}");
            None
        }
        Timing::WhileIndexing => {
            // The copy exists on the node, then the first semantic call starts the index; the
            // edits follow while it is being built.
            let exec = serde_json::json!({"argv": ["true"]});
            tool(addr, &root, "code_exec", exec).await;
            let (a, r) = (addr, root.clone());
            let first = tokio::spawn(async move { sync(a, &r).await });
            tokio::time::sleep(Duration::from_millis(300)).await;
            Some(first)
        }
    };
    let parent_batch = [
        (parent.as_str(), PARENT_EDITED),
        (left.as_str(), LEFT_EDITED),
        (right.as_str(), RIGHT_EDITED),
    ];
    let file_batch = [(added.as_str(), ADDED)];
    let batches: Vec<Vec<(&str, &str)>> = match batches {
        Batches::OneBatch => vec![file_batch.iter().chain(&parent_batch).copied().collect()],
        Batches::NewFileThenParent => vec![file_batch.to_vec(), parent_batch.to_vec()],
        Batches::ParentThenNewFile => vec![parent_batch.to_vec(), file_batch.to_vec()],
    };
    let last = batches.len() - 1;
    for (n, batch) in batches.into_iter().enumerate() {
        for (rel, text) in batch {
            write(&root, rel, text);
        }
        if n == last {
            break;
        }
        sync(addr, &root).await;
    }
    if let Timing::ReadyAfterTest = timing {
        let args = serde_json::json!({"path": "app", "filter": "added_module_makes_seven"});
        let test = tool(addr, &root, "code_test", args).await;
        assert!(test.contains("1 passed"), "the module's test ran: {test}");
    }
    // The last batch reaches the node with the first of these calls; all answers count.
    let mut found = Vec::new();
    for file in [&added, &left, &right] {
        let report = diagnostics(addr, &root, Path::new(file)).await;
        found.extend(problems(file, &report));
    }
    if let Some(first) = warm_up {
        first.await.expect("the first call ends");
    }
    let check = serde_json::json!({"path": "app"});
    let check = tool(addr, &root, "code_check", check).await;
    assert!(
        check.contains("rust check: OK"),
        "cargo compiles the state the reports describe: {check}"
    );
    fixture::positive_control(addr, &root, &left).await;
    found
}

/// Runs every sequence against one gateway; the failures of all of them are reported together.
async fn run_all(sequences: &[(Place, Batches, Timing)]) {
    assert!(
        prod_code_engine_generic::ridx_binary().is_some(),
        "this live test needs the Rust Intelligence server (ridx) on the build node"
    );
    let gateway = Gateway::start();
    let mut failures = Vec::new();
    for &(place, batches, timing) in sequences {
        let started = Instant::now();
        let found = run(gateway.addr, place, batches, timing).await;
        let took = started.elapsed();
        let verdict = if found.is_empty() {
            "clean"
        } else {
            "NOT CLEAN"
        };
        eprintln!("{place:?} / {batches:?} / {timing:?}: {verdict} in {took:?}");
        for line in &found {
            eprintln!("    {line}");
        }
        if !found.is_empty() {
            failures.push(format!("{place:?} / {batches:?} / {timing:?}: {found:#?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "sequences whose reports disagree with cargo:\n{}",
        failures.join("\n")
    );
}

/// The 12 sequences that are clean on the current revision: a regression guard.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_rust_submodule_resolves_in_its_neighbours_after_every_sync_sequence() {
    let mut sequences = Vec::new();
    for batches in [
        Batches::OneBatch,
        Batches::NewFileThenParent,
        Batches::ParentThenNewFile,
    ] {
        for timing in TIMINGS {
            sequences.push((Place::InCrate, batches, timing));
        }
    }
    for timing in TIMINGS {
        sequences.push((Place::OutsideByPath, Batches::OneBatch, timing));
    }
    assert_eq!(sequences.len(), 12);
    run_all(&sequences).await;
}

/// #2117 as it reproduces: a module outside the crate directory, reached through `#[path]`, whose
/// new file and parent `mod` edit arrive in separate syncs. Cargo compiles every state; Rust
/// Intelligence keeps reporting `added.rs` as in no crate. Its incremental reindex looks for new
/// `.rs` files only under the package's `src`, `tests`, `benches` and `examples`, so a file
/// outside the package directory is never seen as new and the index keeps the file list of its
/// last build. Parent first reproduces on every machine; new file first, on the hosted CI runner.
/// Run it with `--ignored`: it fails until the analyzer is fixed, and nothing here hides that.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "#2117: Rust Intelligence misses a module added outside the package directory"]
async fn a_path_included_submodule_added_in_two_syncs_is_linked_to_the_crate() {
    let mut sequences = Vec::new();
    for batches in [Batches::ParentThenNewFile, Batches::NewFileThenParent] {
        for timing in TIMINGS {
            sequences.push((Place::OutsideByPath, batches, timing));
        }
    }
    run_all(&sequences).await;
}
