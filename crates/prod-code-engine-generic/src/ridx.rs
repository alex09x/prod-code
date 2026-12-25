/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What Rust Intelligence (`ridx lsp`) declares beyond LSP, and how its answers are trusted:
//! a diagnostic pull that waits for the compiler's diagnostics of the version sent, and
//! `ridx/status` for whether an index answer is final.

use anyhow::{Result, anyhow};
use serde_json::Value;
use std::time::Duration;

use crate::engine::GenericLspEngine;

pub(crate) mod coverage;
mod index_state;
mod safe_delete;
mod start;
mod status;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_idle;

pub use safe_delete::safe_delete_outcome;
pub use status::{
    RIDX_GATE_WAIT, compiling_buffers, index_behind, index_building, index_failure,
    loaded_index_busy, may_answer_from_loaded_index,
};

/// `capabilities.experimental.ridx.requestOptions.minVersion`: requests may carry `minVersion`.
pub fn declares_min_version(capabilities: &Value) -> bool {
    level(capabilities, "/experimental/ridx/requestOptions/minVersion") >= 1
}

/// `capabilities.experimental.ridx.methods["textDocument/diagnostic"]`: a pull with
/// `minVersion: N` answers the compiler's diagnostics of version N, an empty list only when
/// that compile found nothing, and fails when it has none. A ridx that takes `minVersion` but
/// does not declare this (0.3.10, 0.3.11) gates the pull on its index, not on the compile, and
/// can answer `[]` for text it never type-checked.
pub fn declares_compiler_pulls(capabilities: &Value) -> bool {
    declares_min_version(capabilities)
        && level(
            capabilities,
            "/experimental/ridx/methods/textDocument~1diagnostic",
        ) >= 1
}

/// `capabilities.experimental.ridx.methods["ridx/status"]`.
pub fn declares_status(capabilities: &Value) -> bool {
    level(capabilities, "/experimental/ridx/methods/ridx~1status") >= 1
}

/// Version 2 of `ridx/status`: each root says `pendingChanges` from the moment a save or a
/// watched-file change is recorded until an index that read it is loaded.
pub fn declares_pending_changes(capabilities: &Value) -> bool {
    level(capabilities, "/experimental/ridx/methods/ridx~1status") >= 2
}

/// `capabilities.experimental.ridx.methods["ridx/safeDelete"]`: the method exists.
pub fn declares_safe_delete(capabilities: &Value) -> bool {
    level(capabilities, "/experimental/ridx/methods/ridx~1safeDelete") >= 1
}

/// Version 2 of `ridx/safeDelete`: it refuses with `staleIndex` while any change it has been
/// told of (a watched file, a save) is not indexed yet, so its "no uses" covers every saved file.
pub fn declares_fresh_safe_delete(capabilities: &Value) -> bool {
    level(capabilities, "/experimental/ridx/methods/ridx~1safeDelete") >= 2
}

/// Map legacy client and gateway methods only when the server advertises support.
pub fn ridx_alias(capabilities: &Value, method: &str) -> Option<&'static str> {
    let (alias, pointer) = match method {
        "rust-analyzer/viewSyntaxTree" => (
            "ridx/syntaxTree",
            "/experimental/ridx/methods/ridx~1syntaxTree",
        ),
        "rust-analyzer/expandMacro" => (
            "ridx/expandMacro",
            "/experimental/ridx/methods/ridx~1expandMacro",
        ),
        "prodCode/modulePath" => (
            "ridx/modulePath",
            "/experimental/ridx/methods/ridx~1modulePath",
        ),
        "prodCode/structuralReplace" => (
            "ridx/structuralReplace",
            "/experimental/ridx/methods/ridx~1structuralReplace",
        ),
        _ => return None,
    };
    (level(capabilities, pointer) >= 1).then_some(alias)
}

/// Whether the server is Rust Intelligence at all (declares anything under `experimental.ridx`).
pub fn is_ridx(capabilities: &Value) -> bool {
    capabilities.pointer("/experimental/ridx").is_some()
}

fn level(capabilities: &Value, pointer: &str) -> u64 {
    capabilities
        .pointer(pointer)
        .and_then(Value::as_u64)
        .unwrap_or(0)
}
impl GenericLspEngine {
    async fn caps_satisfy(&self, test: fn(&Value) -> bool) -> bool {
        self.capabilities.read().await.as_ref().is_some_and(test)
    }

    /// Whether the server declares the `minVersion` request option.
    pub async fn takes_min_version(&self) -> bool {
        self.caps_satisfy(declares_min_version).await
    }

    /// For Rust Intelligence, the diagnostics of the text last sent for `uri`, and the only
    /// answer: a pull with `minVersion` that fails (timeout, `diagnosticsUnavailable`, a lost
    /// reply) is an error, never replaced by a publication of the same version, which can be
    /// provisional. A ridx that does not declare compiler-backed pulls is refused with what to
    /// upgrade. `None` for every other server.
    /// Which server this is comes from how it was configured (the `ridx` preset), not only
    /// from what it declares: ridx 0.3.8 declares no `experimental.ridx`, and a plain pull of
    /// it answers `[]` for text it never type-checked.
    pub async fn ridx_diagnostics(&self, uri: &str) -> Option<Result<Vec<Value>>> {
        self.ridx_diagnostics_within(uri, self.config.request_timeout)
            .await
    }

    /// [`Self::ridx_diagnostics`] for a caller that can wait `wait` for them: a large package
    /// takes longer to compile than an ordinary request may last (#2373).
    pub async fn ridx_diagnostics_within(
        &self,
        uri: &str,
        wait: Duration,
    ) -> Option<Result<Vec<Value>>> {
        if !(self.config.is_ridx() || self.caps_satisfy(is_ridx).await) {
            return None;
        }
        Some(self.compiler_pull(uri, wait).await)
    }

    async fn compiler_pull(&self, uri: &str, wait: Duration) -> Result<Vec<Value>> {
        if !self.caps_satisfy(declares_compiler_pulls).await {
            anyhow::bail!(
                "this ridx does not declare compiler-backed diagnostic pulls \
                 (capabilities.experimental.ridx.methods[\"textDocument/diagnostic\"]); its \
                 diagnostics of unsaved text can miss errors, so no edit is validated with it. \
                 Upgrade Rust Intelligence"
            );
        }
        let version = self
            .sent
            .read()
            .await
            .get(uri)
            .and_then(|s| s.version)
            .ok_or_else(|| anyhow!("{uri} was not sent with a version"))?;
        // ridx answers after 30 s of its own accord unless it is told how long to wait.
        let request = self.send_request_with_timeout(
            "textDocument/diagnostic",
            serde_json::json!({
                "textDocument": { "uri": uri },
                "minVersion": version,
                "minVersionTimeoutMs": wait.as_millis() as u64,
            }),
            wait,
        );
        let answer = match request.await {
            Ok(answer) if answer.pointer("/error/data/reason") == Some(&"timeout".into()) => {
                let error = anyhow!("ridx had none after {:.0} s", wait.as_secs_f64());
                return Err(self.no_diagnostics_in_time(error, version).await);
            }
            Ok(answer) => answer,
            Err(error) if error.to_string().contains("Timeout waiting for response") => {
                return Err(self.no_diagnostics_in_time(error, version).await);
            }
            Err(error) => return Err(error),
        };
        if let Some(err) = answer.get("error") {
            anyhow::bail!(
                "ridx has no diagnostics for version {version} of {uri}: {} {}",
                err.get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("request failed"),
                err.get("data").map(Value::to_string).unwrap_or_default()
            );
        }
        match answer.pointer("/result/kind").and_then(Value::as_str) {
            Some("full") => answer
                .pointer("/result/items")
                .and_then(Value::as_array)
                .cloned()
                .ok_or_else(|| anyhow!("ridx answered a full report without items for {uri}")),
            other => Err(anyhow!(
                "ridx answered a {} report for version {version} of {uri}; only a full report \
                 for that version counts",
                other.unwrap_or("malformed")
            )),
        }
    }

    /// `error` of a pull that ran out of time, with what ridx was doing meanwhile.
    async fn no_diagnostics_in_time(&self, error: anyhow::Error, version: i64) -> anyhow::Error {
        let limit = Duration::from_secs(1);
        let status = tokio::time::timeout(limit, self.ridx_status(limit)).await;
        let (state, advice) = match status {
            Ok(Ok(value)) => match index_failure(&value).or_else(|| index_building(&value)) {
                None if compiling_buffers(&value) => (
                    "the compiler is still checking the package".to_string(),
                    "`code_validate_edits` with `compile: true` (`validate --compile`) runs the \
                     project's own check instead",
                ),
                state => (
                    state.unwrap_or_else(|| "no rebuild reported".to_string()),
                    "Check `prod-code status` and retry when indexing finishes",
                ),
            },
            _ => (
                "ridx/status unavailable".to_string(),
                "Check `prod-code status` and retry when indexing finishes",
            ),
        };
        error.context(format!(
            "waiting for compiler diagnostics for document version {version}: {state}. {advice}. \
             No validation result"
        ))
    }

    /// `ridx/safeDelete {textDocument, position}` for a server that declares it: the
    /// WorkspaceEdit that deletes the item, or an error with the refusal's reason and the uses
    /// still left. `None` when the server does not declare the method.
    ///
    /// A deletion is written at once, so it is asked only of a ridx that refuses (`staleIndex`)
    /// while any saved change it has been told of is not indexed yet (version 2 of the method),
    /// and only while `ridx/status` shows every root indexed, without an error, not rebuilding.
    /// A caller saved in another file a moment ago is then never missed for an older index.
    pub async fn ridx_safe_delete(&self, params: &Value) -> Option<Result<Value>> {
        if !self.caps_satisfy(declares_safe_delete).await {
            return None;
        }
        Some(self.fresh_safe_delete(params).await)
    }

    async fn fresh_safe_delete(&self, params: &Value) -> Result<Value> {
        if !self.caps_satisfy(declares_fresh_safe_delete).await {
            anyhow::bail!(
                "this ridx's safe delete can read an index that has not caught up with changes \
                 saved in other files, so nothing is deleted with it. Upgrade Rust Intelligence \
                 (methods[\"ridx/safeDelete\"] >= 2)"
            );
        }
        let status = self.ridx_status(self.config.request_timeout).await?;
        if let Some(reason) = index_failure(&status) {
            anyhow::bail!("{reason}; nothing is deleted until it is indexed");
        }
        if index_building(&status).is_some() {
            // An idle root is indexed only once something starts it; a deletion is never
            // written meanwhile, so the caller asks again when the build is done.
            let started = self.start_idle_indexes(&status).await.unwrap_or_default();
            let reason = index_behind(&status, &started).unwrap_or_default();
            let ask = if !started.is_empty() {
                "; ask again in a minute"
            } else {
                ""
            };
            anyhow::bail!("{reason}{ask}; nothing is deleted until it is indexed");
        }
        let request = serde_json::json!({
            "textDocument": params.get("textDocument").cloned().unwrap_or(Value::Null),
            "position": params.get("position").cloned().unwrap_or(Value::Null),
        });
        let answer = self.send_request("ridx/safeDelete", request).await?;
        // An error is not translated for the client: the uses are named below the checkout.
        let here = url::Url::from_directory_path(&self.workspace_root);
        let here = here.map(String::from).unwrap_or_default();
        safe_delete_outcome(&answer)
            .map_err(|refusal| anyhow!("{}", refusal.to_string().replace(&here, "")))
    }

    async fn ridx_status(&self, timeout: std::time::Duration) -> Result<Value> {
        // Boxed: the status request goes through `send_request_with_timeout`, which calls the
        // index gate (not for `ridx/status` itself, which needs no index).
        let answer =
            Box::pin(self.send_request_with_timeout("ridx/status", serde_json::json!({}), timeout))
                .await?;
        answer.get("result").cloned().ok_or_else(|| {
            anyhow!(
                "ridx/status failed: {}",
                answer
                    .get("error")
                    .map(Value::to_string)
                    .unwrap_or_default()
            )
        })
    }

    /// For Rust Intelligence after it has reported its index ready: an error when `ridx/status`
    /// shows a root whose index failed or is not built. The progress `end` is sent for a failed
    /// build too, and an older index may still answer, so the end alone does not make an index
    /// answer final.
    ///
    /// A root being rebuilt, or with reported changes not indexed yet, is waited for (up to the
    /// index wait): a question asked right after a sync or a command wrote a file must not be
    /// answered from the index of the files before it. When the wait ends and every root has a
    /// loaded index, a read-only question (`method`) is answered from it with the note returned
    /// here, which marks the answer not final; a rebuild that outlasts every wait no longer
    /// refuses navigation for as long as edits keep coming (#2101).
    ///
    /// A current index that lacks targets gives a note for a question about uses (#2411).
    pub(crate) async fn ridx_index_gate(
        &self,
        method: &str,
    ) -> Result<Option<prod_code_protocol::readiness::Busy>> {
        if !self.caps_satisfy(declares_status).await {
            // A server configured as ridx that declares no status at all (0.3.8) cannot say
            // whether its index is current either.
            if self.config.is_ridx() {
                anyhow::bail!(
                    "this ridx does not report whether its index covers the latest changes \
                     (ridx/status 2); upgrade Rust Intelligence"
                );
            }
            return Ok(None);
        }
        if !self.caps_satisfy(declares_pending_changes).await {
            anyhow::bail!(
                "this ridx does not report whether its index covers the latest changes \
                 (ridx/status 2), so an answer could come from files as they were before; \
                 upgrade Rust Intelligence"
            );
        }
        // One deadline bounds the whole wait: every status request and every pause gets only
        // what is left of it.
        let wait = status::gate_wait(method, self.config.index_wait);
        let deadline = tokio::time::Instant::now() + wait;
        let behind_after = |behind: String| {
            anyhow!(
                "{behind}, still after {:.1}s; ask again in a minute. code_outline, code_grep \
                 and code_exec do not need the index and work meanwhile",
                wait.as_secs_f64()
            )
        };
        let mut last = "the ridx index did not prove current".to_string();
        let mut last_status: Option<Value> = None;
        let mut attempted = false;
        let mut started: Vec<String> = Vec::new();
        let mut started_at = tokio::time::Instant::now();
        // The wait is over: a read-only question is answered from the loaded index, marked not
        // final, when there is one; anything else is refused with how far the index got.
        let at_deadline = |last: String, last_status: Option<Value>| match last_status
            .as_ref()
            .and_then(|status| loaded_index_busy(status, wait))
        {
            Some(busy) if may_answer_from_loaded_index(method) => Ok(Some(busy)),
            _ => Err(behind_after(last)),
        };
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                return at_deadline(last, last_status);
            }
            let status = match tokio::time::timeout(left, self.ridx_status(left)).await {
                Ok(status) => status?,
                Err(_) => return at_deadline(last, last_status),
            };
            if let Some(reason) = index_failure(&status) {
                return Err(anyhow!("{reason}; its index answers are not final"));
            }
            // A root no build is running for never becomes indexed by waiting: the first
            // question for it starts the build, once per question.
            if !attempted && !start::idle_unbuilt_roots(&status).is_empty() {
                attempted = true;
                let result = self.start_idle_indexes(&status).await;
                if let Err(error) = &result {
                    tracing::warn!("could not start the ridx index of an idle root: {error:#}");
                }
                started = result.unwrap_or_default();
                started_at = tokio::time::Instant::now();
            }
            // The message follows the current state, not the start: a root that moved on, or
            // that is still idle after the grace, is no longer "just started".
            started = start::still_idle(&started, &status);
            if started_at.elapsed() >= start::START_GRACE {
                started.clear();
            }
            let Some(behind) = index_behind(&status, &started) else {
                return Ok(coverage::uses_left_out(method, &status));
            };
            last = behind;
            last_status = Some(status);
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            tokio::time::sleep(left.min(std::time::Duration::from_millis(100))).await;
        }
    }
}
