/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The command line of `prod-code drop`, read before the main command tree: the command needs
//! no checkout, node placement or handshake, so it is parsed on its own and run first.

use clap::Parser;
use std::path::PathBuf;

/// `prod-code drop [--path PATH | KEY] [--wait SECS]`: hand back a checkout's copy on every
/// node. Removes `<folder>--<hash>` with its `target/` and indexes and prints one line per node.
/// Works for a checkout that is already deleted. A copy a session or running command still uses
/// answers busy (exit status 1). For deleted worktrees use the synced path or exact key. With no argument it
/// drops the current checkout's copy.
#[derive(Parser, Debug)]
#[command(name = "prod-code drop", version)]
pub struct DropArgs {
    /// Remote gateway address(es): `host:port[,host:port...]`.
    #[arg(
        short,
        long,
        env = "PROD_CODE_REMOTE",
        default_value = "127.0.0.1:9400"
    )]
    pub remote: String,
    /// Pin to one gateway endpoint (`host:port`); a drop still reaches every node.
    #[arg(long, env = "PROD_CODE_PIN_NODE", value_name = "ENDPOINT")]
    pub pin_node: Option<String>,
    /// A copy key (`<folder>--<8 hex digits>` or `<repo>--wt-<8 hex digits>`) or a checkout path.
    #[arg(conflicts_with = "path")]
    pub target: Option<String>,
    /// The checkout path whose copy to drop; it may no longer exist.
    #[arg(long)]
    pub path: Option<PathBuf>,
    /// Wait up to this many seconds for a running session or command to end before answering
    /// busy.
    #[arg(long, value_name = "SECS", default_value_t = 0)]
    pub wait: u64,
}

impl DropArgs {
    /// The main options as the rest of startup expects them.
    pub fn cli(&self) -> super::Cli {
        super::Cli {
            remote: self.remote.clone(),
            pin_node: self.pin_node.clone(),
            command: None,
        }
    }
}
