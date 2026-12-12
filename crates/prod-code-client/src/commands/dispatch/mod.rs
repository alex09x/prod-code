/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

pub mod exec;
pub mod ops;
pub mod query;
pub mod query_graph;
pub mod refactor_ast;
pub mod refactor_class;
pub mod refactor_members;
pub mod refactor_params;

pub use exec::*;
pub use ops::*;
pub use query::*;
pub use query_graph::*;
pub use refactor_ast::*;
pub use refactor_class::*;
pub use refactor_members::*;
pub use refactor_params::*;

use crate::cli::{Commands, QueryCommands};
use anyhow::Result;
use std::net::SocketAddr;
use std::path::Path;

pub struct DispatchContext<'a> {
    pub remote: SocketAddr,
    pub remotes: &'a [SocketAddr],
    pub placement_key: &'a str,
    pub cwd_engine: Option<&'static str>,
    pub lsp_engine: Option<&'static str>,
    pub cwd_root: Option<&'a Path>,
}

pub async fn dispatch(cmd: Commands, cx: DispatchContext<'_>) -> Result<()> {
    match cmd {
        Commands::Query(QueryCommands::Grep {
            pattern,
            target_path,
            path,
            fixed_strings,
            ignore_case,
            include,
            exclude,
            max_results,
            context,
        }) => {
            let resolved_path = path
                .or(target_path)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .map(std::path::PathBuf::from);
            let opts = prod_code_mcp::grep::GrepOptions {
                pattern,
                path: resolved_path,
                fixed_strings,
                ignore_case,
                include,
                exclude,
                max_results,
                context,
            };
            crate::commands::query::run_grep_cli(cx.remote, opts).await
        }
        Commands::Query(cmd) => dispatch_query(cmd, &cx).await,
        Commands::Run(cmd) => dispatch_exec(cmd, &cx).await,
        Commands::Ops(cmd) => dispatch_ops(cmd, &cx).await,
        Commands::Edit(cmd) => dispatch_refactor_ast(cmd, &cx).await,
        Commands::Params(cmd) => dispatch_refactor_params(cmd, &cx).await,
        cmd @ Commands::Class(_) => dispatch_refactor_class(cmd, &cx).await,
        cmd @ Commands::Members(_) => dispatch_refactor_members(cmd, &cx).await,
    }
}

#[cfg(test)]
mod tests;
