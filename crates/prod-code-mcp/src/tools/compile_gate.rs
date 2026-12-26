/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use anyhow::Result;
use prod_code_protocol::readiness::{READING_ANY, READING_MEMBER};
use std::net::SocketAddr;
use std::path::Path;

#[cfg(test)]
mod tests;

pub(crate) fn resolve_file_path(workspace_root: &Path, path_str: &str) -> std::path::PathBuf {
    let p = std::path::PathBuf::from(path_str);
    if p.is_absolute() {
        if p.exists() {
            p
        } else if let Some(rel) =
            crate::remote_fs::workspace_relative_path(workspace_root, path_str)
        {
            workspace_root.join(rel)
        } else {
            let rel = path_str.trim_start_matches('/');
            let in_ws = workspace_root.join(rel);
            if in_ws.exists() { in_ws } else { p }
        }
    } else {
        workspace_root.join(p)
    }
}

/// The parameters of a question about `file` whose answer is shown and nothing is written from. A
/// Rust one may then be answered before the index has the latest changes.
pub fn for_reading(file: &Path, params: serde_json::Value) -> serde_json::Value {
    marked(file, params, true.into())
}

/// [`for_reading`] of a question that has often no answer, so that nothing is no reason to wait.
pub(crate) fn for_reading_any(file: &Path, params: serde_json::Value) -> serde_json::Value {
    marked(file, params, READING_ANY.into())
}

fn marked(file: &Path, mut params: serde_json::Value, how: serde_json::Value) -> serde_json::Value {
    if crate::sync::engine_for_file(file) == Some("rust") {
        params[READING_MEMBER] = how;
    }
    params
}

/// Helper to connect, initialize, and execute a targeted LSP request against the remote gateway.
pub fn execute_lsp_query<'a>(
    remote: SocketAddr,
    workspace_root: &'a Path,
    file_path: &'a Path,
    method: &'a str,
    params: serde_json::Value,
) -> impl std::future::Future<Output = Result<serde_json::Value>> + Send + 'a {
    Box::pin(async move {
        let remote = if crate::cluster::nested_engine(workspace_root, &file_path.to_string_lossy())
            .is_some()
        {
            crate::cluster::route_for_path(remote, workspace_root, file_path.to_str())
                .await
                .unwrap_or(remote)
        } else {
            remote
        };
        // One long-lived session per checkout for the life of this process (see
        // crate::session::pooled_query): local edits are pushed before the query.
        crate::session::pooled_query(remote, workspace_root, file_path, method, params).await
    })
}

/// Refuses to write a plan that left references it did not rewrite. With `verify: "compile"` the
/// planner runs as a dry run and the compile gate writes its files, so its own refusal never
/// comes; the gate judges compilation, and neither it nor `force` completes a plan (#446).
pub(crate) fn refuse_incomplete(apply: bool, unmatched: &[String]) -> Result<()> {
    anyhow::ensure!(
        !apply || unmatched.is_empty(),
        "{} reference(s) were not rewritten; nothing was written:\n  {}",
        unmatched.len(),
        unmatched.join("\n  ")
    );
    Ok(())
}

/// The gate's note when the compiler refuses a write, and the hint that `force` writes it anyway;
/// a tool whose refusal `force` does not lift replaces the hint.
pub(crate) const REJECTED: &str = "\nnothing was written: the compiler rejects it.";
pub(crate) const FORCE_HINT: &str = " Pass `force: true` to write it anyway.\n";

/// What asking the compiler added to a write tool's run.
pub(crate) struct CompileGate {
    pub(crate) text: String,
    pub(crate) passed: bool,
    pub(crate) applied: bool,
}

/// `verify: "compile"`. The tool has built its edit without writing it; the compiler judges it in
/// a shadow of the workspace, and only a result both the analyzer and the compiler accept is
/// written. The overlay check alone does not see an unresolved type (#63), which is precisely
/// what a tool that creates or moves a name can produce.
pub(crate) async fn compile_gate(
    remote: SocketAddr,
    root: &Path,
    files: &[(String, String)],
    analyzer_clean: bool,
    apply: bool,
    force: bool,
) -> Result<CompileGate> {
    if !analyzer_clean && !force {
        return Ok(CompileGate {
            text: "\nthe compiler was not asked: the analyzer already rejects the result\n".into(),
            passed: false,
            applied: false,
        });
    }
    let verdict = crate::compile_check::check(remote, root, files).await?;
    let mut text = verdict.render();
    let mut applied = false;
    if apply {
        if verdict.passed || force {
            let files: std::collections::BTreeMap<std::path::PathBuf, String> = files
                .iter()
                .map(|(p, t)| (std::path::PathBuf::from(p), t.clone()))
                .collect();
            crate::refactor::apply_workspace_edit(
                root,
                &crate::signature::whole_file_edit(&files),
            )?;
            applied = true;
        } else {
            text.push_str(REJECTED);
            text.push_str(FORCE_HINT);
        }
    }
    Ok(CompileGate {
        text,
        passed: verdict.passed,
        applied,
    })
}
