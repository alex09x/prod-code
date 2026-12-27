/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Share the on-disk index. Once a client supplies different text, its edits
//! belong to a private LSP process and cannot change another client's answers.

use super::SessionView;
use crate::state::SessionMeta;
use anyhow::{Context, Result};
use prod_code_engine_generic::GenericLspEngine;
use serde_json::Value;
use std::sync::Arc;

impl SessionView {
    pub(crate) fn session_server(&self) -> Option<&Arc<GenericLspEngine>> {
        let private = self.private_ridx.get().map(|it| &it.server);
        private.or(self.workspace.generic_engine.as_ref())
    }

    pub(crate) async fn prepare_rust_message(
        &self,
        method: Option<&str>,
        message: &Value,
        meta: &SessionMeta,
    ) -> Result<()> {
        let Some(server) = self.session_server().filter(|s| s.config.is_ridx()) else {
            return Ok(());
        };
        let params = &message["params"];
        let uri = params.pointer("/textDocument/uri").and_then(Value::as_str);
        match method {
            Some(
                "textDocument/typeDefinition" | "ridx/expandMacro" | "rust-analyzer/expandMacro",
            ) => {
                server
                    .check_rust_position(uri.context("missing URI")?, &params["position"])
                    .await?;
            }
            Some("textDocument/didOpen" | "textDocument/didChange") => {
                if self.private_ridx.get().is_some() || self.validation_guard.is_some() {
                    return Ok(());
                }
                // A pooled client resends the full file after syncing it. Keep that
                // client on the process that received the watched-file events.
                let full_text = if method == Some("textDocument/didOpen") {
                    params["textDocument"]["text"].as_str()
                } else {
                    match params["contentChanges"].as_array().map(Vec::as_slice) {
                        Some([change]) if change.get("range").is_none() => change["text"].as_str(),
                        _ => None,
                    }
                };
                if let (Some(uri), Some(text)) = (uri, full_text)
                    && let Ok(url) = url::Url::parse(uri)
                    && let Ok(path) = url.to_file_path()
                    && path.starts_with(&self.workspace.root)
                    && tokio::fs::read_to_string(path)
                        .await
                        .is_ok_and(|disk| disk == text)
                {
                    return Ok(());
                }
                self.private_ridx
                    .get_or_try_init(|| async {
                        let reservation = meta
                            .workspace_manager
                            .as_ref()
                            .map(|manager| manager.admission().try_reserve("rust"))
                            .transpose()
                            .map_err(|_| {
                                anyhow::anyhow!("no capacity for a private Rust session")
                            })?;
                        let _permit = self.workspace.engine_load_semaphore.acquire().await?;
                        anyhow::ensure!(
                            self.accounted.reusable_for("rust"),
                            "Rust workspace policy changed"
                        );
                        let private = Arc::new(
                            GenericLspEngine::spawn(&self.workspace.root, server.config.clone())
                                .await?,
                        );
                        let settling = reservation.map(|it| it.settle());
                        server.copy_session_to(self.session_id, &private).await?;
                        server.close_session(self.session_id).await?;
                        let mut registered = self
                            .accounted
                            .private_servers
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        registered.retain(|server| server.strong_count() > 0);
                        registered.push(Arc::downgrade(&private));
                        Ok::<_, anyhow::Error>(super::session::PrivateServer {
                            server: private,
                            _settling: settling.unwrap_or_default(),
                        })
                    })
                    .await?;
            }
            _ => {}
        }
        Ok(())
    }
}
