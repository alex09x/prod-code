/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use anyhow::{Context, Result};
use std::net::SocketAddr;
use std::path::Path;

use super::exec_handler::{parse_exec_argv, resolve_exec_subdir};
use super::resolve_file_path;
use super::symbols::resolve_symbol;
use crate::protocol::McpToolCallResult;

pub(crate) async fn handle_search(
    remote: SocketAddr,
    workspace_root: &Path,
    args: &serde_json::Value,
) -> Result<McpToolCallResult> {
    let query = args
        .get("query")
        .or_else(|| args.get("pattern"))
        .and_then(|v| v.as_str())
        .context(
            "Missing 'query' argument (expected `query: \"...\"`, optional `path` and `limit`)",
        )?;
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let (target_remote, target_root, subpath) = match args.get("path").and_then(|v| v.as_str()) {
        None => (remote, workspace_root.to_path_buf(), None),
        Some(raw_path) if raw_path.trim().is_empty() => {
            (remote, workspace_root.to_path_buf(), None)
        }
        Some(raw_path) => {
            let resolved = resolve_file_path(workspace_root, raw_path);
            anyhow::ensure!(resolved.exists(), "search path `{raw_path}` does not exist");
            let canonical_ws = std::fs::canonicalize(workspace_root)
                .unwrap_or_else(|_| workspace_root.to_path_buf());
            let canonical_path =
                std::fs::canonicalize(&resolved).unwrap_or_else(|_| resolved.clone());
            if canonical_path.starts_with(&canonical_ws) {
                let sub = crate::exec::subdir_of(&canonical_ws, &canonical_path);
                (remote, workspace_root.to_path_buf(), sub)
            } else {
                let other_root = if canonical_path.join(".git").exists() {
                    canonical_path.clone()
                } else {
                    crate::sync::other_checkout(workspace_root, &canonical_path)
                        .unwrap_or_else(|| canonical_path.clone())
                };
                let other_remote = crate::cluster::route_for_checkout(remote, &other_root)
                    .await
                    .unwrap_or(remote);
                let sub = crate::exec::subdir_of(&other_root, &canonical_path);
                (other_remote, other_root, sub)
            }
        }
    };
    let files = match args.get("files") {
        None => false,
        Some(value) => value.as_bool().context("files must be a boolean")?,
    };
    let resp = crate::search::search_mode(
        target_remote,
        &target_root,
        query,
        limit,
        subpath.as_deref(),
        files,
    )
    .await?;
    Ok(McpToolCallResult::text(crate::search::render(&resp, query)))
}

fn parse_string_or_list(val: Option<&serde_json::Value>) -> Vec<String> {
    match val {
        Some(serde_json::Value::String(s)) if !s.trim().is_empty() => vec![s.trim().to_string()],
        Some(serde_json::Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| v.as_str().map(str::trim))
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

pub(crate) async fn handle_grep(
    remote: SocketAddr,
    workspace_root: &Path,
    args: &serde_json::Value,
) -> Result<McpToolCallResult> {
    let pattern = args
        .get("pattern")
        .or_else(|| args.get("query"))
        .and_then(|v| v.as_str())
        .context("Missing 'pattern' argument (expected `pattern: \"...\"`)")?;
    let path = args
        .get("path")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from);
    let fixed_strings = args
        .get("fixed_strings")
        .or_else(|| args.get("literal"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let ignore_case = args
        .get("ignore_case")
        .or_else(|| args.get("case_insensitive"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let mut include = parse_string_or_list(args.get("include"));
    if include.is_empty() {
        include = parse_string_or_list(args.get("glob"));
    }
    let exclude = parse_string_or_list(args.get("exclude"));
    let max_results = args
        .get("max_results")
        .or_else(|| args.get("limit"))
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .unwrap_or(crate::grep::DEFAULT_MAX_RESULTS);
    let context = args.get("context").and_then(|v| v.as_u64()).unwrap_or(0) as usize;

    let opts = crate::grep::GrepOptions {
        pattern: pattern.to_string(),
        path,
        fixed_strings,
        ignore_case,
        include,
        exclude,
        max_results,
        context,
    };
    let report = crate::grep::run_grep(workspace_root, Some(remote), &opts).await?;
    Ok(McpToolCallResult::text(report.render()))
}

pub(crate) async fn handle_slice(
    remote: SocketAddr,
    workspace_root: &Path,
    args: &serde_json::Value,
) -> Result<McpToolCallResult> {
    let (file_path, line, character, symbol_based) =
        if let Some(sym) = args.get("symbol").and_then(|v| v.as_str()) {
            let hint = args.get("path").and_then(|v| v.as_str()).map(Path::new);
            let hit = resolve_symbol(remote, workspace_root, sym, hint).await?;
            (hit.path, hit.line, hit.col, true)
        } else {
            let path_str = args
                .get("path")
                .and_then(|v| v.as_str())
                .context("Missing 'path' argument (or pass 'symbol')")?;
            let line =
                args.get("line")
                    .and_then(|v| v.as_u64())
                    .context("Missing 'line' argument (or pass 'symbol')")? as u32;
            let character = args.get("character").and_then(|v| v.as_u64()).unwrap_or(1) as u32;
            (
                resolve_file_path(workspace_root, path_str),
                line,
                character,
                false,
            )
        };

    let depth = args
        .get("depth")
        .and_then(|v| v.as_u64())
        .unwrap_or(crate::slice::DEFAULT_DEPTH as u64) as u32;
    let max_bytes = args
        .get("max_bytes")
        .and_then(|v| v.as_u64())
        .unwrap_or(crate::slice::DEFAULT_MAX_BYTES as u64) as usize;
    let dataflow = args
        .get("dataflow")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let target_line = args
        .get("target_line")
        .and_then(|v| v.as_u64())
        .map(|v| v as u32)
        .or_else(|| (dataflow && !symbol_based).then_some(line));
    let target_var = args
        .get("target_var")
        .and_then(|v| v.as_str())
        .map(str::to_string);

    let options = crate::slice::SliceOptions {
        depth,
        max_bytes,
        dataflow,
        target_line,
        target_var,
    };
    let report = crate::slice::slice_with_options(
        remote,
        workspace_root,
        &file_path,
        line,
        character,
        options,
    )
    .await?;
    let rendered = report.render();
    if report.items.is_empty() {
        return Ok(McpToolCallResult::error(format!(
            "no slice items found: {rendered}"
        )));
    }
    let mut result = McpToolCallResult::text(rendered);
    result.structured_content = Some(serde_json::json!({
        "incomplete": !report.gaps.is_empty() || report.truncated > 0 || report.seed_over_budget,
        "truncated": report.truncated > 0 || report.seed_over_budget,
        "coverage": {"depth_limit":report.depth_limit,"unexpanded":report.unexpanded,"external":report.external.len(),"unsupported":report.unsupported.len(),"gaps":report.gaps.len()}
    }));
    Ok(result)
}

pub(crate) async fn handle_shadow_run(
    remote: SocketAddr,
    workspace_root: &Path,
    args: &serde_json::Value,
) -> Result<McpToolCallResult> {
    let argv = parse_exec_argv(args)?;
    if argv.is_empty() {
        return Ok(McpToolCallResult::error("'argv' is empty".to_string()));
    }
    let specs = crate::shadow::parse_specs(workspace_root, args, None)?;
    let timeout_secs = args
        .get("timeout_secs")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let parallel = args.get("parallel").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let tail_bytes = args
        .get("tail_bytes")
        .and_then(|v| v.as_u64())
        .unwrap_or(16 * 1024) as usize;
    let apply = args.get("apply").and_then(|v| v.as_bool()).unwrap_or(false);
    let in_memory = args
        .get("in_memory")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || args.get("ram").and_then(|v| v.as_bool()).unwrap_or(false);
    let subdir = resolve_exec_subdir(workspace_root, args.get("cwd").and_then(|v| v.as_str()))?;
    let outcome = crate::shadow::run_shadow(
        remote,
        workspace_root,
        subdir.as_deref(),
        &specs,
        argv.clone(),
        vec![("CARGO_TERM_COLOR".to_string(), "never".to_string())],
        timeout_secs,
        parallel,
        tail_bytes,
        in_memory,
    )
    .await?;
    let applied = match (apply, outcome.winner) {
        (true, Some(i)) => Some(crate::shadow::apply_hypothesis(workspace_root, &specs[i])?),
        _ => None,
    };
    let text = crate::shadow::render_report(&outcome, &argv, applied.as_deref(), tail_bytes);
    Ok(if outcome.winner.is_some() {
        McpToolCallResult::text(text)
    } else {
        McpToolCallResult::error(text)
    })
}

pub(crate) async fn handle_validate_edits(
    remote: SocketAddr,
    workspace_root: &Path,
    args: &serde_json::Value,
) -> Result<McpToolCallResult> {
    let proposal = super::validation_proposal::ValidationProposal::parse(workspace_root, args)?;
    let edits = proposal.texts(workspace_root);
    let notes = proposal.notes();
    if proposal.spec.edits.is_empty() {
        return Ok(McpToolCallResult::error(
            "the change touches no file that can be checked".to_string(),
        ));
    }
    let also_check: Vec<std::path::PathBuf> = args
        .get("also_check")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .map(|p| resolve_file_path(workspace_root, p))
                .collect()
        })
        .unwrap_or_default();
    for path in &also_check {
        crate::shadow::relative_edit_path(workspace_root, path)?;
    }
    let reports =
        crate::diagnostics::validate_texts_interactive(remote, workspace_root, &edits, &also_check)
            .await?;
    let errors: usize = reports.iter().map(|r| r.errors).sum();
    let warnings: usize = reports.iter().map(|r| r.warnings).sum();
    let excluded: usize = reports
        .iter()
        .filter(|r| r.is_platform_excluded().is_some())
        .count();
    let active = reports.len().saturating_sub(excluded);
    let mut text = if excluded > 0 {
        format!(
            "{} file(s) checked ({} active, {} platform-excluded): {errors} error(s), {warnings} warning(s)\n{notes}",
            reports.len(),
            active,
            excluded
        )
    } else {
        format!(
            "{} file(s) checked together: {errors} error(s), {warnings} warning(s)\n{notes}",
            reports.len()
        )
    };
    for report in &reports {
        text.push_str(&report.render());
    }
    let mut errors = errors;
    let analyzer_errors = errors;
    let borrow_check = args.get("borrow_check").and_then(|v| v.as_bool()) == Some(true);
    let compile = args.get("compile").and_then(|v| v.as_bool()) == Some(true);
    let mut compiler = None;
    if compile || borrow_check {
        let (compiled_errors, compiled) =
            super::compiler_proposal::compile_proposal(remote, workspace_root, &proposal).await?;
        text.push_str(&format!("\n{compiled}"));
        errors += compiled_errors;
        compiler = Some(serde_json::json!({
            "errors": compiled_errors,
            "borrow_check": borrow_check,
            "report": compiled.trim_end(),
        }));
    }
    // `json: true` gives the same outcome as one JSON object (#1456): the per-file analyzer
    // reports, their totals, and the compiler's count with its report text when it ran.
    let text = if args.get("json").and_then(|v| v.as_bool()) == Some(true) {
        serde_json::to_string_pretty(&serde_json::json!({
            "accepted": errors == 0,
            "files": reports.len(),
            "platform_excluded": excluded,
            "analyzer_errors": analyzer_errors,
            "warnings": warnings,
            "notes": notes.lines().filter(|l| !l.trim().is_empty()).collect::<Vec<_>>(),
            "reports": reports,
            "compiler": compiler,
        }))?
    } else {
        text.trim_end().to_string()
    };
    Ok(if errors == 0 {
        McpToolCallResult::text(text)
    } else {
        McpToolCallResult::error(text)
    })
}
