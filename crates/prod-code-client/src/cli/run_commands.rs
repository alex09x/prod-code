/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use clap::Subcommand;
use prod_code_client::divergent_bench::WorkspaceMode;
use std::path::PathBuf;

/// Build, test and validation commands run on the node.
#[derive(Subcommand, Debug)]
pub enum RunCommands {
    /// Check a proposed replacement for a file without writing it: prod-code validate <file> --from NEW (or stdin).
    /// Supports source files (via remote LSP), JSON manifests, Markdown documentation, and SVG/XML graphics (via syntax parsers).
    Validate {
        /// The file the proposed content is for (not needed with `--diff`)
        file: Option<PathBuf>,
        /// Path of the proposed content; stdin when omitted
        #[arg(long)]
        from: Option<PathBuf>,
        /// Check a proposed unified diff against CURRENT on-disk files: a path, or `-` for
        /// stdin. Submit it before applying the edits; Git HEAD is not the patch base. Every
        /// touched file is checked together. For already-written edits, use FILE --from FILE
        /// and --with OTHER=OTHER instead.
        #[arg(long, conflicts_with_all = ["from", "with"])]
        diff: Option<PathBuf>,
        /// Another proposed file, checked together with the first in one overlay: FILE=NEW.
        /// Repeat it for each file of a multi-file change.
        #[arg(long = "with", value_name = "FILE=NEW")]
        with: Vec<String>,
        /// Also run the project's check command (Mitts' check by default, Cargo's check with `[rust] runner = "cargo"`, `go build`, `tsc`) on the
        /// proposed text in a shadow copy on the node: errors the analyzer does not report
        /// (borrow checker, private items of another crate) (#376).
        #[arg(long)]
        compile: bool,
        /// Incremental stream validation: validate code as streamed line-by-line or chunk-by-chunk from stdin,
        /// intercepting hallucinated methods and type errors on the fly before turn completion (Roadmap 7.7).
        #[arg(long)]
        stream: bool,
        /// Single chunk to feed to an incremental stream validation session (Roadmap 7.7).
        #[arg(long, conflicts_with = "from")]
        chunk: Option<String>,
        /// Session ID for stateful incremental stream validation (Roadmap 7.7).
        #[arg(long)]
        session: Option<String>,
        /// Mark the stream session as closed/final on this chunk (Roadmap 7.7).
        #[arg(long)]
        close: bool,
        /// Reset the stream session state before feeding this chunk (Roadmap 7.7).
        #[arg(long)]
        reset: bool,
        /// Enforce compiler and borrow-checker verification proof in a shadow copy on the node (Roadmap 7.7).
        #[arg(long)]
        borrow_check: bool,
        #[arg(long)]
        json: bool,
    },
    /// Compile-check the workspace remotely (Rust: Mitts by default, Cargo with `[rust] runner = "cargo"`; go build) with structured diagnostics.
    Check {
        /// The crate, package or directory to run in (a nested project, or one member of a
        /// workspace), as `path` for the MCP tools; the current directory by default (#323).
        #[arg(short = 'p', long)]
        path: Option<PathBuf>,
        #[arg(long, default_value_t = 0)]
        timeout_secs: u64,
        /// Print the full report as JSON instead of text.
        #[arg(long, default_value_t = false)]
        json: bool,
        /// Apply the compiler's machine-applicable fixes, then check again (Rust).
        #[arg(long, default_value_t = false)]
        fix: bool,
        /// An environment variable for the command (repeatable): `--env RUST_BACKTRACE=1`.
        #[arg(long = "env", value_name = "KEY=VALUE", conflicts_with = "fix")]
        env: Vec<String>,
        /// Print each diagnostic and test result as a JSON line as it arrives, and the report as
        /// the last line.
        #[arg(long, default_value_t = false)]
        events: bool,
    },
    /// Lint the workspace remotely (Rust: Clippy through Mitts by default, through Cargo with `[rust] runner = "cargo"`; golangci-lint or go vet, ruff,
    /// eslint / biome, clang-tidy) with structured findings.
    Lint {
        /// The crate, package or directory to run in (a nested project, or one member of a
        /// workspace), as `path` for the MCP tools; the current directory by default (#323).
        #[arg(short = 'p', long)]
        path: Option<PathBuf>,
        #[arg(long, default_value_t = 0)]
        timeout_secs: u64,
        #[arg(long, default_value_t = false)]
        json: bool,
        /// Apply the fixes, then lint again: clippy's machine-applicable ones for Rust, the
        /// linter's own fix mode for Python, TypeScript, C++ and Go with a golangci config.
        #[arg(long, default_value_t = false)]
        fix: bool,
        /// An environment variable for the command (repeatable): `--env RUST_BACKTRACE=1`.
        #[arg(long = "env", value_name = "KEY=VALUE", conflicts_with = "fix")]
        env: Vec<String>,
        /// Print each diagnostic and test result as a JSON line as it arrives, and the report as
        /// the last line.
        #[arg(long, default_value_t = false)]
        events: bool,
    },
    /// Run the project's benchmarks remotely (Rust: Mitts by default, Cargo with `[rust] runner = "cargo"`; go test -bench) with parsed results.
    Benchmarks {
        /// Benchmark name filter.
        filter: Option<String>,
        /// The crate, package or directory to run in (a nested project, or one member of a
        /// workspace), as `path` for the MCP tools; the current directory by default (#323).
        #[arg(short = 'p', long)]
        path: Option<PathBuf>,
        #[arg(long, default_value_t = 0)]
        timeout_secs: u64,
        #[arg(long, default_value_t = false)]
        json: bool,
        /// An environment variable for the command (repeatable): `--env RUST_BACKTRACE=1`.
        #[arg(long = "env", value_name = "KEY=VALUE")]
        env: Vec<String>,
        /// Print each diagnostic and test result as a JSON line as it arrives, and the report as
        /// the last line.
        #[arg(long, default_value_t = false)]
        events: bool,
    },
    /// Run tests remotely (Rust: Mitts by default, Cargo with `[rust] runner = "cargo"`; go test -json), optionally filtered by name.
    Test {
        /// Test name filter (mitts test TESTNAME / go test -run).
        filter: Option<String>,
        /// The crate, package or directory to run in (a nested project, or one member of a
        /// workspace), as `path` for the MCP tools; the current directory by default (#323).
        #[arg(short = 'p', long)]
        path: Option<PathBuf>,
        #[arg(long, default_value_t = 0)]
        timeout_secs: u64,
        #[arg(long, default_value_t = false)]
        json: bool,
        /// An environment variable for the command (repeatable): `--env RUST_BACKTRACE=1`.
        #[arg(long = "env", value_name = "KEY=VALUE")]
        env: Vec<String>,
        /// Print each diagnostic and test result as a JSON line as it arrives, and the report as
        /// the last line.
        #[arg(long, default_value_t = false)]
        events: bool,
    },
    /// Run a build/test/lint command on the remote gateway inside this checkout's server copy:
    /// prod-code exec -- mitts test -p my-crate
    ///
    /// Exit code: the command's own, or 1 when it was killed or timed out. 125 when prod-code
    /// has no exit code to pass on, because the command did not start or the connection was
    /// lost while it ran. A command that loses its client is killed, and it is not run again.
    Exec {
        /// Kill the command after this many seconds (0 = server default, 1 hour).
        #[arg(long, default_value_t = 0)]
        timeout_secs: u64,
        /// Also kill it when it makes no progress for this many seconds: no output, and next to no
        /// CPU time or I/O of its processes, so a quiet compiler goes on (0 = no such limit).
        #[arg(long, default_value_t = 0)]
        idle_timeout_secs: u64,
        /// Do not copy back files the command changed on the server (formatters, generators,
        /// lockfiles are pulled back by default).
        #[arg(long, default_value_t = false)]
        no_pull: bool,
        /// An environment variable for the command (repeatable): `--env RUST_BACKTRACE=1`.
        #[arg(long = "env", value_name = "KEY=VALUE")]
        env: Vec<String>,
        /// Command and arguments (put `--` before them).
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// Try several hypotheses (sets of proposed file contents) against a command, each in a
    /// private shadow of the server workspace; print every outcome and the winner's diff.
    ShadowRun {
        /// JSON spec: {"hypotheses":[{"name":"h1","edits":[{"path":"src/x.rs","file":"h1-x.rs"}],"delete":["old.rs"]}]}
        /// (`file` is read relative to the spec file; `new_text` inlines the content).
        spec: PathBuf,
        /// Kill a hypothesis after this many seconds (0 = server default, 1 hour).
        #[arg(long, default_value_t = 0)]
        timeout_secs: u64,
        /// Hypotheses to run at once (0 = server default: cores / 8).
        #[arg(long, default_value_t = 0)]
        parallel: usize,
        /// Write the winning hypothesis into the checkout.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Run hypotheses in a lightweight RAM-backed (/dev/shm) in-memory overlay shadow root
        /// (Roadmap 7.4). Refused on a node that cannot mount overlays, instead of running in
        /// the shared workspace copy.
        #[arg(long, alias = "in-memory", default_value_t = false)]
        ram: bool,
        /// Print this many bytes from the end of each hypothesis's output (the node keeps at
        /// least 64 KiB, or this many if more).
        #[arg(long, default_value_t = 4000)]
        tail_bytes: usize,
        /// Command and arguments (put `--` before them).
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// Benchmark throughput and concurrency across workspaces and worktrees.
    Bench {
        /// Target workspace directories (or worktrees). If omitted, uses current working directory.
        #[arg(short, long, num_args = 1..)]
        workspaces: Vec<PathBuf>,
        /// Number of concurrent client worker connections.
        #[arg(short, long, default_value_t = 16)]
        concurrency: usize,
        /// Pipeline depth per connection (in-flight queries sent without waiting).
        #[arg(short, long, default_value_t = 8)]
        depth: usize,
        /// Benchmark duration in seconds.
        #[arg(long, default_value_t = 5)]
        duration_secs: u64,
    },
    /// Multi-worktree divergence and correctness benchmark: forks isolated git worktrees from a
    /// base repo (a real Rust or Go repository), applies controlled mutations (signature change,
    /// dependency manifest change, untracked file), then hammers them with concurrent LSP queries
    /// from a simulated agent fleet to assert zero cross-worktree bleed.
    DivergentBench {
        /// Base git repository to fork worktrees from. If omitted, a disposable scratch
        /// repository with a synthetic fixture crate is created instead.
        #[arg(long)]
        base_repo: Option<PathBuf>,
        /// Scratch directory to materialize the origin clone and worktrees in. Defaults to a
        /// temp directory that is cleaned up afterwards.
        #[arg(long)]
        workdir: Option<PathBuf>,
        /// Number of concurrent simulated workers (minimum 10).
        #[arg(long, default_value_t = 12)]
        workers: usize,
        /// Number of queries each worker issues against its assigned worktree.
        #[arg(long, default_value_t = 5)]
        queries_per_worker: usize,
        /// Keep the generated scratch worktrees on disk after the run for inspection.
        #[arg(long, default_value_t = false)]
        keep_workdir: bool,
        /// Server workspace mapping: `shared` coalesces all worktrees onto one server
        /// workspace (production behaviour), `isolated` gives each worktree its own.
        #[arg(long, value_enum, default_value_t = WorkspaceMode::Isolated)]
        mode: WorkspaceMode,
        /// One gateway session per worker (sync/handshake once, then only queries), like a
        /// long-lived MCP agent. Default: fresh connection with pre-flight sync per query.
        #[arg(long, default_value_t = false)]
        persistent: bool,
        /// Persistent mode: drop the connection without a goodbye after this percentage of
        /// queries (simulated agent SIGKILL) and verify the gateway retires the sessions.
        #[arg(long, default_value_t = 0)]
        churn: u8,
        /// How many worktrees to fork, a multiple of 4: every mutation kind (untouched,
        /// signature change, manifest change, untracked file) that many times over four.
        #[arg(long, default_value_t = 4)]
        worktrees: usize,
    },
}
