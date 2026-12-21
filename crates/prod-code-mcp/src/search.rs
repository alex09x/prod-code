/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Intent search from the client side (roadmap 8.4): ask the gateway to rank the workspace's
//! declarations against a question, and render the hits. Shared by the MCP tool `code_search`
//! and the CLI `prod-code search`.

use crate::sync::{WorkspaceIdentity, push_workspace_sync, workspace_identity};
use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{SearchRequest, SearchResponse, WireMessage};
use std::net::SocketAddr;
use std::path::Path;

/// Sends the query and returns the gateway's answer.
pub async fn search(
    remote: SocketAddr,
    root: &Path,
    query: &str,
    limit: usize,
    subpath: Option<&str>,
) -> Result<SearchResponse> {
    search_mode(remote, root, query, limit, subpath, false).await
}

/// Require acknowledgement so older workers cannot silently return declarations.
pub async fn search_mode(
    remote: SocketAddr,
    root: &Path,
    query: &str,
    limit: usize,
    subpath: Option<&str>,
    files: bool,
) -> Result<SearchResponse> {
    anyhow::ensure!(!query.trim().is_empty(), "empty query");
    let identity: WorkspaceIdentity = workspace_identity(root);
    // The search syncs the checkout first: the pin is confirmed before that (#1793).
    let mut framed = crate::cluster::connect_gated(remote, root, "this search")
        .await?
        .framed;
    push_workspace_sync(&mut framed, root, &identity, None)
        .await
        .context("pre-flight workspace sync failed")?;
    framed
        .send(WireMessage::SearchRequest(SearchRequest {
            files,
            client_workspace_root: root.to_string_lossy().to_string(),
            base_workspace_name: Some(identity.name.clone()),
            query: query.to_string(),
            limit,
            subpath: subpath.map(str::to_string),
            client_agent: Some(prod_code_protocol::detect_client_agent()),
            client_host: Some(prod_code_protocol::client_host()),
        }))
        .await?;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let msg = tokio::time::timeout_at(deadline, framed.next())
            .await
            .map_err(|_| anyhow::anyhow!("gateway search timed out after 30s"))?;
        match msg {
            Some(Ok(WireMessage::SearchResponse(resp))) => {
                let _ = framed
                    .send(WireMessage::Disconnect {
                        reason: "search finished".to_string(),
                    })
                    .await;
                if let Some(error) = resp.error {
                    anyhow::bail!("search refused: {error}");
                }
                anyhow::ensure!(
                    !files || resp.file_search_notes.is_some(),
                    "the selected worker does not support file search; upgrade prod-code-server"
                );
                return Ok(resp);
            }
            Some(Ok(WireMessage::Pong)) | Some(Ok(WireMessage::LspPayload(_))) => {}
            Some(Ok(other)) => anyhow::bail!("unexpected message during search: {other:?}"),
            Some(Err(e)) => anyhow::bail!("frame decode error during search: {e}"),
            None => anyhow::bail!("gateway closed the connection during the search"),
        }
    }
}

/// How the ranking was made: by words only, or by words and meaning, and how much of the
/// index has its vectors yet, plus typed graph fusion when applied.
fn ranking(resp: &SearchResponse) -> String {
    let graph_note = if resp.graph_fused.unwrap_or(false) {
        " and typed graph"
    } else {
        ""
    };
    match resp.dense {
        None => format!(
            "lexical{graph_note} only: the gateway has no embedding model, so a question sharing no words with the code or its comments finds nothing"
        ),
        Some(d) if d.embedded >= resp.indexed_declarations => {
            format!("ranked by words{graph_note} and by meaning")
        }
        Some(d) => format!(
            "ranked by words{graph_note}{}; {} of {} declarations embedded{}",
            if d.used { " and by meaning" } else { " only" },
            d.embedded,
            resp.indexed_declarations,
            if d.embedding {
                " so far, the rest in the background"
            } else {
                ", and no more are being embedded: the gateway could not load the model for declarations"
            }
        ),
    }
}

/// What a zero-hit answer did not search: the source languages it skipped and their file counts.
/// Empty when every source file was indexed, so a miss over indexed files gets no note.
fn coverage_note(resp: &SearchResponse) -> String {
    if resp.skipped_languages.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = resp
        .skipped_languages
        .iter()
        .map(|s| format!("{} {} {}", s.files, s.language, plural_files(s.files)))
        .collect();
    format!(
        " Not indexed, so not searched: {}. A miss here may be missing coverage, not an absence.",
        parts.join(", ")
    )
}

fn plural_files(n: usize) -> &'static str {
    if n == 1 { "file" } else { "files" }
}

/// One line per hit, best first, with the doc sentence that earned it and attributable rank reasons.
pub fn render(resp: &SearchResponse, query: &str) -> String {
    if let Some(notes) = &resp.file_search_notes {
        let mut out = format!(
            "{} matching file(s) in {} ms ({} text files, {} declarations)",
            resp.hits.len(),
            resp.took_ms,
            resp.indexed_files,
            resp.indexed_declarations
        );
        for note in notes {
            out.push_str(&format!("\n{note}"));
        }
        for (i, hit) in resp.hits.iter().enumerate() {
            out.push_str(&format!(
                "\n{:>2}. {}:{}  {}\n    {}",
                i + 1,
                hit.file,
                hit.line,
                hit.rank_reasons.as_deref().unwrap_or_default().join(", "),
                hit.signature
            ));
        }
        return out;
    }
    if resp.hits.is_empty() {
        return format!(
            "no declaration matches `{query}` ({} declarations in {} files searched; {}).{}",
            resp.indexed_declarations,
            resp.indexed_files,
            ranking(resp),
            coverage_note(resp)
        );
    }
    let mut out = format!(
        "{} hit(s) for `{}` in {} ms ({} declarations, {} files; {})\n",
        resp.hits.len(),
        query,
        resp.took_ms,
        resp.indexed_declarations,
        resp.indexed_files,
        ranking(resp)
    );
    for (i, hit) in resp.hits.iter().enumerate() {
        let container = hit
            .container
            .as_deref()
            .map(|c| format!("{c}::"))
            .unwrap_or_default();
        out.push_str(&format!(
            "\n{:>2}. [{}] {}{}  {}:{}\n    {}\n",
            i + 1,
            hit.kind,
            container,
            hit.name,
            hit.file,
            hit.line,
            hit.signature
        ));
        if !hit.doc.is_empty() {
            out.push_str(&format!("    {}\n", hit.doc));
        }
        if let Some(reasons) = &hit.rank_reasons
            && !reasons.is_empty()
        {
            let score_str = hit
                .score
                .as_deref()
                .map(|s| format!(" [score {s}]"))
                .unwrap_or_default();
            out.push_str(&format!(
                "    attribution{score_str}: {}\n",
                reasons.join("; ")
            ));
        }
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests;
