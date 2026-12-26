/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What ridx does without an index of every change: questions about one place, and closed files.

use anyhow::{Context, Result};
use prod_code_protocol::readiness::Busy;
use serde_json::Value;
use std::time::Duration;
use url::Url;

use crate::engine::GenericLspEngine;

use super::lacking::{goes_by_text, lacking, note_of_failure, note_without_index};
use super::reported::real;
use super::status::is_loaded;
use super::{coverage, declares_pending_changes, index_failure, loaded_index_busy, only_reads};

/// Whether `method` is asked without a wait for the index: a question about one place, which ridx
/// answers from the text and the index that it has.
pub(crate) fn is_unwaited(method: &str) -> bool {
    matches!(
        method,
        "textDocument/hover" | "textDocument/declaration" | "ridx/expandMacro"
    )
}

/// Whether a root has no index yet, and the first one is being built.
fn builds_its_first(status: &Value) -> bool {
    let mut roots = status["roots"].as_array().into_iter().flatten();
    roots.any(|root| root["indexed"] == false && root["building"] == true)
}

/// The file that `params` ask about, named below its root as the changed ones are.
fn asked_file(status: &Value, params: &Value) -> Option<String> {
    let uri = Url::parse(params.pointer("/textDocument/uri")?.as_str()?).ok()?;
    let path = real(&uri.to_file_path().ok()?);
    let mut roots = status["roots"].as_array()?.iter();
    let below = roots.find_map(|root| path.strip_prefix(root["root"].as_str()?).ok())?;
    Some(below.to_string_lossy().into_owned())
}

impl GenericLspEngine {
    /// The note for a question that does not wait, if its answer is read: a type can be the one of
    /// before a change.
    ///
    /// While the first index is built ridx holds such a question for 30 s, longer than it is waited
    /// for here. So it is refused with how far that is, as any other.
    pub(crate) async fn note_without_wait(
        &self,
        method: &str,
        params: &Value,
    ) -> Result<Option<Busy>> {
        let is_read = only_reads(params) && method == "textDocument/hover";
        // Whether it builds its first index the server tells without being asked.
        if !(is_read || self.busy().is_some()) || !self.caps_satisfy(declares_pending_changes).await
        {
            return Ok(None);
        }
        let Some(status) = self.ridx_status_of_now().await else {
            // It answers one question after the other, and is at a long one.
            let unknown = "the server did not say in time whether its index has the latest changes. \
                           A type can be the one of before a change";
            return Ok(is_read.then(|| Busy::early(unknown.to_string())));
        };
        if builds_its_first(&status) {
            let gate = self.ridx_index_gate(method, true, Some(status)).await;
            let note = gate.with_context(|| format!("'{method}' is not asked"))?;
            return Ok(note.filter(|_| is_read));
        }
        if !is_read {
            return Ok(None);
        }
        let Some(lacks) = lacking(&status) else {
            // Nothing is on its way after a run that failed.
            return Ok(match index_failure(&status) {
                Some(reason) if is_loaded(&status) => {
                    coverage::note_for(method, &status, Some(note_of_failure(&reason)))
                }
                Some(reason) => Some(Busy::early(note_without_index(&reason))),
                None => loaded_index_busy(&status, Duration::ZERO),
            });
        };
        let asked = asked_file(&status, params);
        let note = lacks.note_on_types(asked.as_deref());
        Ok(coverage::note_for(method, &status, note))
    }

    /// Whether this is a ridx that goes by the text that files have on disk, as it does since
    /// 0.6.0. An older one has to have a file open to know of a change in it.
    pub async fn reads_closed_files(&self) -> bool {
        let is_ridx = self.config.is_ridx() && self.caps_satisfy(declares_pending_changes).await;
        is_ridx && (self.ridx_status_of_now().await).is_some_and(|status| goes_by_text(&status))
    }

    /// An error names files by the path that they have on this node, and nobody translates its
    /// text. Below the checkout the path is the one that the client knows.
    pub(super) fn name_files_below_the_root(&self, answer: &mut Value) {
        let Some(message) = answer.pointer_mut("/error/message") else {
            return;
        };
        let here = &self.workspace_root;
        let real = here.canonicalize().unwrap_or_else(|_| here.clone());
        let Some(text) = message.as_str() else { return };
        let below = [here, &real].iter().fold(text.to_string(), |text, root| {
            text.replace(&format!("{}/", root.display()), "")
        });
        *message = below.into();
    }
}
