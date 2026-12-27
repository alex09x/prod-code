/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The gateway daemon: parse the command line, set logging up, and run the server.

use anyhow::Result;
use prod_code_gateway::ServerCli;
use std::io::IsTerminal;

/// Keep gateway diagnostics at debug level and server traffic at info.
const DEFAULT_LOG_FILTER: &str = "info,prod_code_gateway=debug,prod_code_engine_generic=info";

use prod_code_gateway::ensure_blocking_stdio;

fn main() -> Result<()> {
    ensure_blocking_stdio();
    // The exec shim is recognised before anything else: it sets up no logging, parses none of
    // the server's arguments and runs no async runtime, so that it stays small (#255).
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if args
        .get(1)
        .is_some_and(|flag| flag == "--search-parser-helper")
    {
        return prod_code_gateway::search::files::parser_helper();
    }
    if args
        .get(1)
        .is_some_and(|flag| flag == prod_code_gateway::exec_shim::SHIM_FLAG)
    {
        std::process::exit(prod_code_gateway::exec_shim::run(&args[2..]));
    }
    serve(configure_glibc_malloc_arenas())
}

fn configure_glibc_malloc_arenas() -> Option<bool> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        if std::env::var_os("MALLOC_ARENA_MAX").is_some()
            || std::env::var_os("GLIBC_TUNABLES").is_some()
        {
            return None;
        }
        // SAFETY: this runs before the async runtime or the global Rayon worker pool starts.
        Some(unsafe { libc::mallopt(libc::M_ARENA_MAX, 4) != 0 })
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        None
    }
}

#[tokio::main]
async fn serve(arena_limit_applied: Option<bool>) -> Result<()> {
    ensure_blocking_stdio();
    tracing_subscriber::fmt()
        .with_ansi(std::io::stderr().is_terminal())
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| DEFAULT_LOG_FILTER.into()),
        )
        .init();
    match arena_limit_applied {
        Some(true) => tracing::info!(
            max_arenas = 4,
            "set the default glibc allocator arena limit"
        ),
        Some(false) => tracing::warn!("failed to set the glibc allocator arena limit"),
        None => {}
    }
    if let Some(limit) = prod_code_gateway::open_files::raise_limit() {
        tracing::info!(limit, "raised the limit of open files");
    }
    let cli = ServerCli::parse_with_config()?;
    tracing::info!(rust_server = ?cli.rust_server, "Rust server");
    prod_code_gateway::run(cli).await
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_LOG_FILTER, configure_glibc_malloc_arenas};

    #[test]
    fn the_default_filter_parses_and_limits_generic_server_logging() {
        let filter: tracing_subscriber::EnvFilter = DEFAULT_LOG_FILTER.parse().expect("parses");
        let shown = filter.to_string();
        for directive in ["prod_code_engine_generic=info", "prod_code_gateway=debug"] {
            assert!(shown.contains(directive), "{directive} in {shown}");
        }
        assert!(
            !DEFAULT_LOG_FILTER.contains(' '),
            "no stray spaces from the line breaks"
        );
    }

    #[test]
    fn the_glibc_arena_limit_respects_operator_overrides() {
        let has_override = std::env::var_os("MALLOC_ARENA_MAX").is_some()
            || std::env::var_os("GLIBC_TUNABLES").is_some();
        let configured = configure_glibc_malloc_arenas();
        if cfg!(all(target_os = "linux", target_env = "gnu")) && !has_override {
            assert_eq!(configured, Some(true));
        } else {
            assert_eq!(configured, None);
        }
    }
}
