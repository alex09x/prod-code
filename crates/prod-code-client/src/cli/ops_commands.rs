/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use crate::cert;
use crate::package;
use clap::Subcommand;
use std::path::PathBuf;

/// Process, cluster and maintenance commands.
#[derive(Subcommand, Debug)]
pub enum OpsCommands {
    /// Install or inspect the bundled search skill offline for detected agents.
    Skill {
        #[command(subcommand)]
        action: crate::skill::Action,
    },
    /// Register local and SSH workers or supervise them in the background.
    #[cfg(unix)]
    Node {
        #[command(subcommand)]
        action: crate::setup::nodes::Action,
    },
    /// Try a gateway over SSH until Ctrl-C. Only the named SSH alias is used.
    Setup(crate::setup::Trial),
    /// Check one explicit --remote without syncing this checkout.
    Doctor {
        /// Run an isolated failing test, definition lookup and passing test.
        #[arg(long, value_parser = ["go", "rust"])]
        language: Option<String>,
    },
    /// Run as an editor's language server (stdio LSP). The language server (ridx,
    /// gopls, clangd, basedpyright, the TypeScript server, sourcekit-lsp) runs on the node
    Lsp {
        /// The language the server is for (rust, go, c, cpp, python, typescript, javascript,
        /// swift); by default the checkout root's
        #[arg(long)]
        language: Option<String>,
        /// Attempt in-process auto-reconnect and LSP state replay on transient network disconnects
        #[arg(long, env = "PROD_CODE_RECONNECT", default_value_t = false)]
        reconnect: bool,
        /// Watchdog idle ping interval in seconds (0 disables periodic watchdog pings)
        #[arg(long, env = "PROD_CODE_WATCHDOG_SECS", default_value_t = 30)]
        watchdog_secs: u64,
    },
    /// Run as Model Context Protocol (MCP) server for AI coding agents.
    Mcp,
    /// Probe the status and latency of the gateway this checkout is placed on.
    Status {
        /// One JSON object: the gateway's status as sent, the address, the round trip and
        /// whether the node is healthy
        #[arg(long)]
        json: bool,
    },
    /// Show every configured gateway node, its status, and where this checkout is placed.
    Cluster {
        /// One JSON object with each configured worker's status or error and the placement
        #[arg(long)]
        json: bool,
        /// Force rebalancing of the active workspace to the quietest roomiest node across the cluster.
        #[arg(long, default_value_t = false)]
        rebalance: bool,
    },
    /// Forget a stale peer address from legacy configuration.
    /// A gateway whose unit still names it in `--peers` brings it back at its next restart.
    ForgetPeer {
        /// The `host:port` the peer is listed under (see `prod-code cluster`).
        address: String,
    },
    /// Inspect DNS and SRV service discovery resolution for *.code.internal or cluster nodes.
    Resolve {
        /// The domain or service query to resolve (e.g. `shop.code.internal`, `cluster.code.internal`, `_prod-code._tcp.code.internal`).
        domain: String,
        /// One JSON object with resolution details, endpoints, and dynamic SRV records.
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Push current worktree delta to remote storage over 10G LAN (or pull files with --pull).
    Sync {
        /// Optional subpath or file to sync.
        path: Option<PathBuf>,
        /// Pull files from the remote gateway workspace into the local checkout instead of pushing.
        #[arg(long, default_value_t = false)]
        pull: bool,
    },
    /// Pull files (including build outputs) from the last exec node's checkout copy: prod-code pull <file...>. Override with --remote NODE.
    Pull {
        /// Files or relative paths to pull from the remote gateway workspace.
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// List one artifact directory without syncing or writing local files.
        #[arg(long)]
        list: bool,
    },
    /// Report a prod-code bug publicly. Outside the public prod-code checkout, refuses tracked
    /// source paths, filenames, stems and declared identifiers, including in dry runs. Use a
    /// neutral reproduction and keep private details in a private incident store with --private-ref.
    ReportIssue {
        /// A searchable title: what went wrong, in which tool or command
        #[arg(long)]
        title: String,
        /// What was run, what came back, what was expected
        #[arg(long, conflicts_with = "body_file")]
        body: Option<String>,
        /// Read the body from this file (`-` for stdin)
        #[arg(long)]
        body_file: Option<PathBuf>,
        /// Id of a private record of the details the issue cannot carry; the issue names it
        #[arg(long)]
        private_ref: Option<String>,
        /// File it even when similar issues exist
        #[arg(long)]
        force: bool,
        /// Show the scrubbed issue without filing it
        #[arg(long)]
        dry_run: bool,
        /// Permit checkout names explicitly when this is another public repository
        #[arg(long)]
        allow_private_names: bool,
        /// A label, repeated for each: one type (bug, enhancement, documentation, perf; bug when
        /// none is given) and the areas it is about (gateway, client, mcp, cluster, worktree,
        /// infra, test), optionally with the roadmap marker
        #[arg(long = "label")]
        labels: Vec<String>,
    },
    /// Usage metrics of every node: who queried what, how often, how fast; exec runs; syncs
    Metrics {
        /// Window in seconds (default 24h; 0 = everything the nodes hold in memory)
        #[arg(long, default_value_t = 86_400)]
        since: u64,
        #[arg(long)]
        json: bool,
    },
    /// Synthesize valid in-scope expressions evaluating to a requested target type
    #[command(alias = "propose-expr")]
    ProposeExpression {
        /// Source file path
        file: PathBuf,
        /// 1-based line number where the expression is needed
        line: u32,
        /// The expected target type, e.g. 'String', '&str', 'u64', 'Option<T>'
        target_type: String,
        /// Output JSON report
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Check for and install updates to prod-code from GitHub releases
    #[command(alias = "self-update")]
    Update {
        /// Only check for updates without installing
        #[arg(long)]
        check: bool,
        /// Force re-installation even if the latest version is already installed
        #[arg(long)]
        force: bool,
        /// Install a specific version / tag (e.g. v0.3.19)
        #[arg(long)]
        tag: Option<String>,
    },
    /// Manage native packages, verify cryptographic integrity, and monitor cluster fleet versions
    Package {
        #[command(subcommand)]
        subcommand: package::PackageSubcommands,
    },
    /// Manage cluster TLS certificates, Root CA, node certificates, pinning, and PKI trust roots
    Cert {
        #[command(subcommand)]
        cmd: cert::CertCommands,
    },
}
