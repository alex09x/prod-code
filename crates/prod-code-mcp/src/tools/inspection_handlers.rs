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
use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{ProdCodeCodec, WireMessage};
use std::net::SocketAddr;
use std::path::Path;
use tokio_util::codec::Framed;
use url::Url;

use super::{execute_lsp_query, resolve_file_path};
use crate::protocol::McpToolCallResult;
use crate::sync::{push_workspace_sync, workspace_identity};

#[cfg(test)]
mod tests;

pub(crate) async fn handle_dependencies(
    workspace_root: &Path,
    args: &serde_json::Value,
) -> Result<McpToolCallResult> {
    let scope_str = args
        .get("scope")
        .and_then(|v| v.as_str())
        .unwrap_or("crates");
    let scope = match scope_str {
        "modules" => crate::dependencies::DependencyScope::Modules,
        _ => crate::dependencies::DependencyScope::Crates,
    };
    let target_path = args.get("path").and_then(|v| v.as_str()).map(Path::new);

    let report = crate::dependencies::analyze_dependencies(workspace_root, scope, target_path)?;
    let output = crate::dependencies::format_dependency_report(&report);
    Ok(McpToolCallResult::text(output))
}

pub(crate) async fn handle_find_duplicates(
    workspace_root: &Path,
    args: &serde_json::Value,
) -> Result<McpToolCallResult> {
    let min_lines = args.get("min_lines").and_then(|v| v.as_u64()).unwrap_or(6) as usize;
    let parameterized = args
        .get("parameterized")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let type3 = args.get("type3").and_then(|v| v.as_bool()).unwrap_or(false);
    let max_groups = args
        .get("max_groups")
        .and_then(|v| v.as_u64())
        .unwrap_or(20) as usize;
    let target_path = args.get("path").and_then(|v| v.as_str()).map(Path::new);

    let options = crate::duplicates::DuplicateOptions {
        min_lines,
        parameterized,
        type3,
        max_groups,
    };

    let report = crate::duplicates::find_duplicates(workspace_root, target_path, options)?;
    let output = crate::duplicates::format_duplication_report(&report);
    Ok(McpToolCallResult::text(output))
}

pub(crate) async fn handle_structural_search(
    workspace_root: &Path,
    args: &serde_json::Value,
) -> Result<McpToolCallResult> {
    let pattern = args
        .get("pattern")
        .and_then(|v| v.as_str())
        .context("Missing 'pattern' argument")?;
    let scope = args.get("path").and_then(|v| v.as_str()).map(Path::new);

    let result = crate::codemod::run_structural_search(workspace_root, pattern, scope)?;
    let output = result.render(25);
    Ok(McpToolCallResult::text(output))
}

pub(crate) async fn handle_propose_expression(
    workspace_root: &Path,
    args: &serde_json::Value,
) -> Result<McpToolCallResult> {
    let path = args
        .get("path")
        .and_then(|v| v.as_str())
        .context("Missing 'path' argument")?;
    let line = args
        .get("line")
        .and_then(|v| v.as_u64())
        .context("Missing 'line' argument")? as u32;
    let target_type = args
        .get("target_type")
        .and_then(|v| v.as_str())
        .context("Missing 'target_type' argument")?;

    let report = crate::expression_synthesis::propose_expressions_in_scope(
        workspace_root,
        path,
        line,
        target_type,
    )?;
    let output = crate::expression_synthesis::format_expression_synthesis_report(&report);
    Ok(McpToolCallResult::text(output))
}

/// A tool's answer with a note for every index question the language server answered while it
/// was still loading or indexing: it may be incomplete, and says so instead of passing for the
/// whole answer (#391).
pub(crate) fn with_indexing_notes(
    result: Result<McpToolCallResult>,
    root: &Path,
) -> Result<McpToolCallResult> {
    let notes = crate::session::take_notes_of_call(root);
    Ok(append_indexing_notes(result?, notes))
}

/// The text under an answer given while the server was busy: what it was doing, that the answer
/// may be incomplete and an empty list is no answer yet, and when to ask again.
pub fn indexing_note_line(note: &crate::session::IndexingNote) -> String {
    if let Some(lacking) = &note.not_indexed {
        // Waiting changes nothing: the targets have to compile first.
        return format!("({}.)", lacking.advice("code_grep", "code_check"));
    }
    if note.early {
        return format!("({}.)", note.text);
    }
    match note.retry_after_secs {
        Some(secs) => format!(
            "(the language server was still {} when asked: this answer may be incomplete, and an empty list is not final. Ask again in about {secs} s.)",
            note.text
        ),
        // A server that does not report: nothing to wait for, so no time to come back at.
        None => "(the language server does not say whether it is still indexing, so an empty list is not proven final. If it matters, check it another way: a text search, or build the project so that the server can index it.)".to_string(),
    }
}

/// The members a structured result gets when its answer was given while the server was busy:
/// the notes as before, and unless the answer did without that work, `answer_final: false` and the
/// longest time to wait.
pub(crate) fn indexing_structured(
    notes: &[crate::session::IndexingNote],
) -> serde_json::Map<String, serde_json::Value> {
    let mut members = serde_json::Map::new();
    if notes.is_empty() {
        return members;
    }
    let texts: Vec<&str> = notes.iter().map(|n| n.text.as_str()).collect();
    members.insert("indexing_notes".into(), serde_json::json!(texts));
    if notes.iter().all(|note| note.early) {
        return members;
    }
    members.insert("answer_final".into(), serde_json::json!(false));
    // Only work the server reported has a time to come back at.
    if let Some(retry) = notes.iter().filter_map(|n| n.retry_after_secs).max() {
        members.insert("retry_after_secs".into(), serde_json::json!(retry));
    }
    members
}

pub(crate) fn append_indexing_notes(
    mut result: McpToolCallResult,
    notes: Vec<crate::session::IndexingNote>,
) -> McpToolCallResult {
    if !notes.is_empty() {
        // A host that shows `structuredContent` in place of the text saw only these notes and
        // lost a text answer (#2114, as #2009 for exec): such an answer goes there too.
        let answer = result.structured_content.is_none().then(|| {
            result
                .content
                .iter()
                .map(|crate::protocol::McpContentItem::Text { text }| text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        });
        let data = result
            .structured_content
            .get_or_insert_with(|| serde_json::json!({}));
        if let Some(object) = data.as_object_mut() {
            if let Some(answer) = answer {
                object.insert("text".into(), answer.into());
            }
            object.extend(indexing_structured(&notes));
        }
    }
    for note in &notes {
        result.content.push(crate::protocol::McpContentItem::Text {
            text: indexing_note_line(note),
        });
    }
    result
}

pub(crate) async fn handle_sync(
    remote: SocketAddr,
    workspace_root: &Path,
    args: serde_json::Value,
) -> Result<McpToolCallResult> {
    let subpath = args.get("path").and_then(|v| v.as_str()).map(Path::new);
    let identity = workspace_identity(workspace_root);
    // An explicit sync is held to the checkout's pin like any other (#1793).
    let mut framed = crate::cluster::connect_gated(remote, workspace_root, "this sync")
        .await?
        .framed;
    let outcome = push_workspace_sync(&mut framed, workspace_root, &identity, subpath).await?;
    let kb = (outcome.bytes_transferred as f64) / 1024.0;
    let remote_root = if outcome.server_workspace_root.is_empty() {
        "(not reported)"
    } else {
        &outcome.server_workspace_root
    };
    let mut info = format!(
        "⚡ Fast-Sync Completed\n\
                 • Files planned: {}\n\
                 • Files updated: {}\n\
                 • Files deleted: {}\n\
                 • Data transferred: {kb:.1} KB\n\
                 • Remote workspace: {remote_root}",
        outcome.planned, outcome.files_updated, outcome.files_deleted
    );
    if let Some(warning) = crate::sync::sync_omission_warning(&outcome.omitted) {
        info.push_str(&format!("\n• {warning}"));
    }
    if let Some(warning) = crate::sync::stale_mirror_warning(&outcome.omitted) {
        info.push_str(&format!("\n• {warning}"));
    }
    let mut result = McpToolCallResult::text(info);
    if !outcome.omitted.is_empty() {
        let cap = outcome.omitted.len().min(64);
        result.structured_content =
            Some(serde_json::json!({ "sync_omitted": &outcome.omitted[..cap] }));
    }
    Ok(result)
}

pub(crate) async fn handle_status(remote: SocketAddr) -> Result<McpToolCallResult> {
    let start = std::time::Instant::now();
    let stream = prod_code_protocol::transport::connect(remote)
        .await
        .with_context(|| format!("Failed to connect to gateway at {remote}"))?;
    let rtt = start.elapsed();
    let mut framed = Framed::new(stream, ProdCodeCodec::new());
    framed.send(WireMessage::StatusRequest).await?;
    if let Some(msg_res) = framed.next().await {
        match msg_res? {
            WireMessage::StatusResponse(resp) => {
                let hours = resp.uptime_seconds / 3600;
                let minutes = (resp.uptime_seconds % 3600) / 60;
                let seconds = resp.uptime_seconds % 60;
                let mem = resp.memory_rss_mb().unwrap_or(0.0);
                let host = match resp.host.describe() {
                    described if described.is_empty() => String::new(),
                    described => format!("\n• Host: {described}"),
                };
                let health = match resp.host.pressure() {
                    Some(why) => format!("SHORT ({why}): new workspaces go to other nodes"),
                    None => "HEALTHY".to_string(),
                };

                let info = format!(
                    "⚡ prod-code Gateway Status\n\
                             • Address: {remote} ({rtt:.2?} RTT)\n\
                             • Server PID: {}\n\
                             • Uptime: {hours}h {minutes}m {seconds}s\n\
                             • Memory RSS: {mem:.2} MB{host}\n\
                             • Active Sessions: {}\n\
                             • Running Commands: {}{}\n\
                             • Loaded Workspaces: {}{}\n\
                             • Queries Handled: {} (in-flight: {})\n\
                             • Engines: {}\n\
                             • Status: {health}",
                    resp.server_pid,
                    resp.active_sessions,
                    resp.running_commands.len(),
                    resp.running_lines()
                        .iter()
                        .map(|line| format!("\n    - {line}"))
                        .collect::<String>(),
                    resp.loaded_workspaces,
                    resp.index_lines()
                        .iter()
                        .map(|line| format!("\n    - {line}"))
                        .collect::<String>(),
                    resp.total_queries,
                    resp.active_queries,
                    resp.detected_engines.join(", ")
                );
                Ok(McpToolCallResult::text(info))
            }
            other => Ok(McpToolCallResult::error(format!(
                "Unexpected response from gateway: {other:?}"
            ))),
        }
    } else {
        Ok(McpToolCallResult::error(
            "Gateway closed connection without status response",
        ))
    }
}

pub(crate) async fn handle_hover(
    remote: SocketAddr,
    workspace_root: &Path,
    args: &serde_json::Value,
) -> Result<McpToolCallResult> {
    let path_str = args
        .get("path")
        .and_then(|v| v.as_str())
        .context("Missing 'path' argument")?;
    let line = args
        .get("line")
        .and_then(|v| v.as_u64())
        .context("Missing 'line' argument")? as u32;
    let character = args
        .get("character")
        .and_then(|v| v.as_u64())
        .context("Missing 'character' argument")? as u32;
    let file_path = resolve_file_path(workspace_root, path_str);
    let file_uri = Url::from_file_path(&file_path)
        .map_err(|_| anyhow::anyhow!("Invalid file path for URI: {:?}", file_path))?
        .to_string();
    let params = serde_json::json!({
        "textDocument": { "uri": file_uri },
        "position": { "line": line.saturating_sub(1), "character": character.saturating_sub(1) }
    });
    let params = crate::tools::compile_gate::for_reading_any(&file_path, params);
    let res = execute_lsp_query(
        remote,
        workspace_root,
        &file_path,
        "textDocument/hover",
        params,
    )
    .await?;
    if let Some(contents) = res.get("contents") {
        if let Some(val) = contents.get("value").and_then(|v| v.as_str()) {
            return Ok(McpToolCallResult::text(val));
        } else if let Some(arr) = contents.as_array() {
            let text = arr
                .iter()
                .filter_map(|i| i.get("value").and_then(|v| v.as_str()))
                .collect::<Vec<_>>()
                .join("\n\n");
            return Ok(McpToolCallResult::text(text));
        }
    }
    Ok(McpToolCallResult::text("No hover information available."))
}
