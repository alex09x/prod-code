/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The command `code_coverage` runs: the planned `cargo llvm-cov` argv passed through the shared
//! Rust runner rule, so Mitts is the default and Cargo is opt-in.

use anyhow::{Context, Result};
use prod_code_protocol::rust_runner::RustRunner;
use std::path::Path;

/// The argv for `code_coverage` arguments `args` in `workspace_root`.
///
/// The default arguments are `--lib --summary-only` under Mitts (it has no `--no-report`) and
/// `--no-report --lib` under Cargo. A user argument the runner lacks is refused.
pub(crate) fn coverage_argv(
    workspace_root: &Path,
    args: &serde_json::Value,
) -> Result<Vec<String>> {
    let runner = RustRunner::load_within(workspace_root, workspace_root)?;
    plan(runner, args)
}

fn plan(runner: RustRunner, args: &serde_json::Value) -> Result<Vec<String>> {
    let workspace = args
        .get("workspace")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let package = args.get("package").and_then(serde_json::Value::as_str);
    anyhow::ensure!(
        !workspace || package.is_none(),
        "choose either a package or `workspace: true`, not both"
    );
    let mut argv = vec!["cargo".to_string(), "llvm-cov".to_string()];
    if workspace {
        argv.push("--workspace".to_string());
    } else if let Some(package) = package {
        anyhow::ensure!(!package.trim().is_empty(), "package must not be empty");
        argv.extend(["-p".to_string(), package.to_string()]);
    }
    let extra_args = match args.get("args") {
        None => match runner {
            RustRunner::Mitts => vec!["--lib".to_string(), "--summary-only".to_string()],
            RustRunner::Cargo => vec!["--no-report".to_string(), "--lib".to_string()],
        },
        Some(serde_json::Value::Array(values)) => values
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_string)
                    .with_context(|| format!("coverage arg must be a string, got {value}"))
            })
            .collect::<Result<Vec<_>>>()?,
        Some(other) => anyhow::bail!("args must be an array of strings, got {other}"),
    };
    argv.extend(extra_args);
    runner.argv(argv)
}

#[cfg(test)]
#[path = "coverage_argv_tests.rs"]
mod tests;
