/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::shared_output::SharedOutputSender;
use crate::*;
use serde_json::{Value, json};
use std::sync::Arc;

/// Shared ridx sessions pull compiler diagnostics. Only an editor expects
/// unsolicited publications, and each edit invalidates any older pull.
pub(super) fn schedule(
    meta: &SessionMeta,
    view: &SessionView,
    message: &Value,
    output: &SharedOutputSender,
    translator: &PathTranslator,
) {
    let Some(method) = message["method"].as_str() else {
        return;
    };
    if !matches!(
        method,
        "textDocument/didOpen"
            | "textDocument/didChange"
            | "textDocument/didSave"
            | "textDocument/didClose"
    ) {
        return;
    }
    let Some(uri) = message
        .pointer("/params/textDocument/uri")
        .and_then(Value::as_str)
    else {
        return;
    };
    let Some(engine) = view.session_server().filter(|e| e.config.is_ridx()) else {
        return;
    };
    let edits = Arc::clone(&meta.edits);
    let path = uri_or_path(uri);
    let generation = {
        let mut versions = edits.lock().unwrap_or_else(|e| e.into_inner());
        let revision = versions.entry(path.clone()).or_default();
        *revision += 1;
        *revision
    };
    let engine = Arc::downgrade(engine);
    let output = output.clone();
    let translator = translator.clone();
    let uri = uri.to_owned();
    let close = method == "textDocument/didClose";
    let version = message
        .pointer("/params/textDocument/version")
        .and_then(Value::as_i64);
    tokio::spawn(async move {
        let current =
            || edits.lock().unwrap_or_else(|e| e.into_inner()).get(&path) == Some(&generation);
        let items = if close {
            // Invalidate the discarded overlay's diagnostics on close.
            Vec::new()
        } else {
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            if !current() {
                return;
            }
            let Some(engine) = engine.upgrade() else {
                return;
            };
            match ManagedLsp::Generic(&engine).diagnostics_for(&uri).await {
                Ok(items) => items,
                Err(error) => {
                    tracing::warn!(%error, "Rust editor diagnostic pull failed");
                    return;
                }
            }
        };
        if !current() {
            return;
        }
        let mut params = json!({"uri": uri, "diagnostics": items});
        if let Some(version) = version {
            params["version"] = json!(version);
        }
        let notification =
            json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":params});
        let frame = translator.translate_lsp_to_client(&notification.to_string());
        let _ = output.send(WireMessage::LspPayload(frame)).await;
    });
}
