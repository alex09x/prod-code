/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use crate::lsp_bridge::resolve_redirect_target;
use crate::timing::QueryTiming;
use crate::workspace::{detect_workspace_name, find_workspace_root};
use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{
    HandshakeRequest, PROTOCOL_VERSION, WireMessage, supported_protocol_versions,
    validate_selected_protocol_version,
};
use std::env;
use std::net::SocketAddr;
use std::path::Path;
use url::Url;

/// Helper to connect, initialize, and execute a targeted LSP request against the remote gateway.
pub async fn execute_lsp_query(
    mut remote: SocketAddr,
    file_path: &Path,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value> {
    let cwd = env::current_dir().context("Failed to determine current working directory")?;

    let abs_path = if file_path.is_absolute() {
        std::fs::canonicalize(file_path).unwrap_or_else(|_| file_path.to_path_buf())
    } else {
        let joined = cwd.join(file_path);
        std::fs::canonicalize(&joined).unwrap_or(joined)
    };

    let ws_root = find_workspace_root(&abs_path).unwrap_or_else(|| cwd.clone());
    let ws_root_str = ws_root.to_string_lossy().to_string();
    let base_ws_name = detect_workspace_name(&ws_root);

    let file_uri = Url::from_file_path(&abs_path)
        .map_err(|_| anyhow::anyhow!("Invalid file path for URI: {:?}", abs_path))?
        .to_string();

    let file_content = tokio::fs::read_to_string(&abs_path)
        .await
        .with_context(|| format!("Failed to read file {:?}", abs_path))?;

    let mut timing = QueryTiming::new();
    // The checkout's pin is confirmed on each connection before its sync (#1793).
    let policy = prod_code_mcp::cluster::policy_for_root(&ws_root)?;
    remote = prod_code_mcp::cluster::place_within(&policy, remote)?;
    let mut framed = {
        let mut attempt = 0;
        let mut refused_by = Vec::new();
        loop {
            attempt += 1;
            let mut framed =
                prod_code_mcp::cluster::connect_gated_with(remote, &ws_root, &policy, "this query")
                    .await?
                    .framed;
            timing.mark("connect");

            let identity = prod_code_mcp::sync::workspace_identity(&ws_root);
            if let Err(e) =
                prod_code_mcp::sync::push_workspace_sync(&mut framed, &ws_root, &identity, None)
                    .await
            {
                tracing::warn!(error = %e, "pre-flight workspace sync failed");
            }
            timing.mark("preflight_sync");

            let (engine_subpath, expected_engine) =
                prod_code_mcp::sync::engine_project(&ws_root, &abs_path);
            let supported_versions = supported_protocol_versions();
            framed
                .send(WireMessage::HandshakeRequest(HandshakeRequest {
                    protocol_version: PROTOCOL_VERSION,
                    supported_versions: Some(supported_versions.clone()),
                    capabilities: Some(prod_code_protocol::ClientCapabilities {
                        redirects: policy.offers_redirects(),
                        ..Default::default()
                    }),
                    client_name: "prod-code-cli".to_string(),
                    client_pid: std::process::id(),
                    auth_token: None,
                    client_workspace_root: ws_root_str.clone(),
                    preferred_engine: engine_subpath
                        .as_ref()
                        .and(expected_engine)
                        .map(str::to_string),
                    base_workspace_name: base_ws_name.clone(),
                    engine_subpath,
                    client_agent: Some(prod_code_protocol::detect_client_agent()),
                    client_host: Some(prod_code_protocol::client_host()),
                    purpose: None,
                    redirect_count: (attempt - 1) as u32,
                    refused_by: refused_by.clone(),
                }))
                .await?;

            let handshake = match framed.next().await {
                Some(Ok(WireMessage::HandshakeResponse(resp))) => resp,
                Some(Ok(WireMessage::Redirect {
                    target_addr,
                    reason,
                })) => {
                    if attempt > 3 {
                        anyhow::bail!("too many gateway redirects: {reason:?}");
                    }
                    policy.check_redirect(&target_addr)?;
                    refused_by.push(remote.to_string());
                    tracing::info!(%target_addr, ?reason, "received transparent redirect from gateway");
                    remote = resolve_redirect_target(&target_addr).with_context(|| {
                        format!("invalid redirect target address: {target_addr}")
                    })?;
                    let store = prod_code_mcp::cluster::PlacementStore::user();
                    store.remember_move(&ws_root, expected_engine, remote);
                    continue;
                }
                other => anyhow::bail!("Unexpected handshake response: {:?}", other),
            };
            validate_selected_protocol_version(handshake.protocol_version, &supported_versions)
                .context("gateway returned an incompatible handshake response")?;

            if attempt == 1
                && let Some(expected) = expected_engine
                && handshake.detected_engine != expected
            {
                prod_code_mcp::sync::clear_sync_cache(&ws_root);
                let _ = framed
                    .send(WireMessage::Disconnect {
                        reason: "engine mismatch; resyncing workspace".to_string(),
                    })
                    .await;
                continue;
            }
            prod_code_mcp::sync::resend_lost_files(
                &ws_root,
                &prod_code_mcp::sync::gateway_node(&framed),
                &handshake.stale_paths,
            );
            timing.mark("handshake");
            break framed;
        }
    };

    let folder_name = ws_root
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("workspace");
    let init_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "processId": null,
            "rootUri": format!("file://{}", ws_root.to_string_lossy()),
            "workspaceFolders": [
                {
                    "name": folder_name,
                    "uri": format!("file://{}", ws_root.to_string_lossy())
                }
            ],
            "capabilities": {
                "workspace": {
                    "workspaceFolders": true,
                    "configuration": true
                },
                "textDocument": {
                    "hover": {
                        "contentFormat": ["markdown", "plaintext"]
                    },
                    "definition": {
                        "linkSupport": true
                    },
                    "documentSymbol": {
                        "hierarchicalDocumentSymbolSupport": true
                    },
                    "references": {}
                }
            }
        }
    });
    framed
        .send(WireMessage::LspPayload(init_req.to_string()))
        .await?;

    let init_deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(10);
    while tokio::time::Instant::now() < init_deadline {
        let remaining = init_deadline - tokio::time::Instant::now();
        match tokio::time::timeout(remaining, framed.next()).await {
            Ok(Some(Ok(WireMessage::LspPayload(resp_json)))) => {
                if serde_json::from_str::<serde_json::Value>(&resp_json)
                    .ok()
                    .filter(|val| val.get("method").is_none())
                    .and_then(|val| val.get("id").and_then(|id| id.as_i64()))
                    == Some(1)
                {
                    break;
                }
            }
            Ok(Some(Ok(_))) => {}
            Ok(Some(Err(e))) => anyhow::bail!("Frame decode error during initialize: {}", e),
            Ok(None) => anyhow::bail!("Server closed connection during initialize"),
            Err(_) => anyhow::bail!("Timeout waiting for initialize response"),
        }
    }

    timing.mark("initialize");
    let initialized = serde_json::json!({
        "jsonrpc": "2.0",
        "method": "initialized",
        "params": {}
    });
    framed
        .send(WireMessage::LspPayload(initialized.to_string()))
        .await?;

    let language_id = prod_code_mcp::lang::language_id_for_path(&abs_path);
    let did_open = serde_json::json!({
        "jsonrpc": "2.0",
        "method": "textDocument/didOpen",
        "params": {
            "textDocument": {
                "uri": file_uri,
                "languageId": language_id,
                "version": 1,
                "text": file_content
            }
        }
    });
    framed
        .send(WireMessage::LspPayload(did_open.to_string()))
        .await?;
    timing.mark("did_open_sent");

    let query_req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": method,
        "params": params
    });
    framed
        .send(WireMessage::LspPayload(query_req.to_string()))
        .await?;

    let query_deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(60);
    while tokio::time::Instant::now() < query_deadline {
        let remaining = query_deadline - tokio::time::Instant::now();
        match tokio::time::timeout(remaining, framed.next()).await {
            Ok(Some(Ok(WireMessage::LspPayload(resp_json)))) => {
                if let Some(note) = busy_note(&resp_json) {
                    eprintln!("{note}");
                    continue;
                }
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&resp_json)
                    .map_err(|_| ())
                    .and_then(|v| {
                        if v.get("method").is_none()
                            && v.get("id").and_then(|id| id.as_i64()) == Some(2)
                        {
                            Ok(v)
                        } else {
                            Err(())
                        }
                    })
                {
                    timing.mark("query_response");
                    timing.report();
                    let did_close = serde_json::json!({
                        "jsonrpc": "2.0",
                        "method": "textDocument/didClose",
                        "params": {
                            "textDocument": {
                                "uri": file_uri
                            }
                        }
                    });
                    let _ = framed
                        .send(WireMessage::LspPayload(did_close.to_string()))
                        .await;
                    let _ = framed
                        .send(WireMessage::Disconnect {
                            reason: "query finished".to_string(),
                        })
                        .await;
                    if let Some(err) = val.get("error") {
                        let message = err
                            .get("message")
                            .and_then(|m| m.as_str())
                            .unwrap_or("unknown error");
                        anyhow::bail!("{method} failed: {message}");
                    }
                    return Ok(val
                        .get("result")
                        .cloned()
                        .unwrap_or(serde_json::Value::Null));
                }
            }
            Ok(Some(Ok(_))) => {}
            Ok(Some(Err(e))) => anyhow::bail!("Frame decode error: {}", e),
            Ok(None) => anyhow::bail!("Remote closed connection prematurely"),
            Err(_) => anyhow::bail!("Timeout waiting for LSP response to {}", method),
        }
    }

    anyhow::bail!("No response received for query {}", method)
}

/// The warning to print for a `prod-code/indexing` note the gateway sends ahead of an answer
/// given while the server was still loading or indexing: that answer may be partial or empty
/// for that reason only (#1520).
fn busy_note(payload: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(payload).ok()?;
    if value.get("method")?.as_str()? != prod_code_protocol::readiness::BUSY_NOTIFICATION {
        return None;
    }
    let busy: prod_code_protocol::readiness::Busy =
        serde_json::from_value(value.get("params")?.clone()).ok()?;
    let lacking = busy.not_indexed.as_ref().map(|lacking| {
        let advice = lacking.advice("`prod-code grep`", "`prod-code check`");
        format!("warning: {advice}")
    });
    let early = busy.early.as_ref().map(|early| format!("note: {early}"));
    if lacking.is_some() || early.is_some() {
        let lines: Vec<String> = [early, lacking].into_iter().flatten().collect();
        return Some(lines.join("\n"));
    }
    if busy.unreported {
        // Nothing to wait for: the server does not say, so there is no time to come back at.
        return Some(
            "warning: the language server does not say whether it is still indexing, so an empty answer below is not proven final; if it matters, check it another way (a text search, or build the project so that the server can index it)".to_string(),
        );
    }
    Some(format!(
        "warning: the language server was still indexing ({}); the answer below may be incomplete, and an empty one is not final: ask again in about {} s",
        busy.describe(),
        busy.retry_after_secs()
    ))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn issue_1793_cli_cross_checkout_query_reaches_its_pinned_node() {
        let target = crate::commands::common::pin_tests::OldPinnedCheckout::new().await;
        let error = super::execute_lsp_query(
            target.other_node(),
            &target.file(),
            "textDocument/hover",
            serde_json::json!({}),
        )
        .await
        .unwrap_err();
        assert!(
            format!("{error:#}").contains("did not confirm the node pin"),
            "{error:#}"
        );
        assert_eq!(target.pin_requests(), 1);
    }

    /// The indexing note is turned into a warning; other messages are not notes (#1520).
    #[test]
    fn an_indexing_note_becomes_a_warning() {
        let note = serde_json::json!({
            "jsonrpc": "2.0",
            "method": prod_code_protocol::readiness::BUSY_NOTIFICATION,
            "params": { "title": "Indexing", "percentage": 25, "for_ms": 4000 }
        })
        .to_string();
        let warning = super::busy_note(&note).expect("a note");
        assert!(warning.contains("still indexing (Indexing"), "{warning}");
        assert!(warning.contains("may be incomplete"), "{warning}");
        // 25% in 4 s: 12 s to go.
        assert!(
            warning.contains("an empty one is not final: ask again in about 12 s"),
            "{warning}"
        );
        // A server that does not report: the warning says so, and gives no time to come back at.
        let silent = serde_json::json!({
            "jsonrpc": "2.0",
            "method": prod_code_protocol::readiness::BUSY_NOTIFICATION,
            "params": { "title": "not reporting", "unreported": true, "for_ms": 3000 }
        })
        .to_string();
        let warning = super::busy_note(&silent).expect("a note");
        assert!(
            warning.contains("does not say whether it is still indexing"),
            "{warning}"
        );
        assert!(warning.contains("not proven final"), "{warning}");
        assert!(!warning.contains("ask again"), "{warning}");
        // Targets the index lacks are named, and waiting is not advised (#2411).
        let lacking = serde_json::json!({
            "jsonrpc": "2.0",
            "method": prod_code_protocol::readiness::BUSY_NOTIFICATION,
            "params": prod_code_protocol::readiness::Busy::not_indexed(prod_code_protocol::readiness::NotIndexed { targets: "`b` of b".to_string(), mendable: true, left: None })
        })
        .to_string();
        let warning = super::busy_note(&lacking).expect("a note");
        assert!(warning.contains("no data for `b` of b"), "{warning}");
        assert!(warning.contains("uses there can be missing"), "{warning}");
        // That an answer did not have to wait is no warning.
        let early = serde_json::json!({
            "jsonrpc": "2.0",
            "method": prod_code_protocol::readiness::BUSY_NOTIFICATION,
            "params": { "title": "rebuilding its index", "for_ms": 3000, "early": "src/a.rs changed and is not in the index yet" }
        })
        .to_string();
        let note = super::busy_note(&early).expect("a note");
        assert!(note.starts_with("note: src/a.rs changed"), "{note}");
        assert!(!note.contains("ask again"), "{note}");
        // The two at once.
        let mut both: serde_json::Value = serde_json::from_str(&early).unwrap();
        both["params"]["not_indexed"] = serde_json::json!({ "targets": "`b` of b" });
        let both = super::busy_note(&both.to_string()).expect("two lines");
        assert!(
            both.starts_with(&note) && both.contains("\nwarning: "),
            "{both}"
        );
        assert_eq!(
            super::busy_note(r#"{"jsonrpc":"2.0","id":2,"result":[]}"#),
            None
        );
        assert_eq!(
            super::busy_note(r#"{"method":"window/logMessage","params":{}}"#),
            None
        );
    }
}
