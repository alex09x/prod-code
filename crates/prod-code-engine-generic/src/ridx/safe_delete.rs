/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! The answer of `ridx/safeDelete`: the edit, or the refusal with what to do about it.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

use crate::engine::GenericLspEngine;

use super::coverage;

/// What a `ridx/safeDelete` refusal whose code alone does not say what to do means, and what to
/// do about it.
fn refusal_explained(reason: &str) -> Option<&'static str> {
    Some(match reason {
        "unlocatedUses" => {
            "the index holds a use of the item whose file it cannot place, so the item may \
             still be used; find it with code_references or a text search, or rebuild the \
             index (remove target/ridx) and try again"
        }
        "staleIndex" => {
            "the index does not cover the current sources yet (a saved change, a file it did \
             not read, or another cfg); try again once it is reindexed"
        }
        "unsavedUses" => "another open buffer has unsaved edits; save them and try again",
        "externallyUsed" => {
            "the item is exported to the linker or is a proc macro, so code outside the \
             workspace may use it"
        }
        "notIndexed" => {
            "the name stands in code of a target that the index has no data for, so the item may \
             still be used"
        }
        "readOnly" => {
            "the file is in no package of the checkout, and Rust Intelligence deletes nothing there; \
             look for uses with code_references and delete the item by hand"
        }
        "containsImpl" => "the module holds an impl that code elsewhere may need",
        _ => return None,
    })
}

/// The places in a list of LSP locations, as "uri:line:column".
fn places(locations: &Value) -> Vec<String> {
    let locations = locations.as_array().into_iter().flatten();
    let place = |location: &Value| {
        let uri = location.get("uri")?.as_str()?;
        let start = location.pointer("/range/start")?;
        let (line, column) = (
            start["line"].as_u64()? + 1,
            start["character"].as_u64()? + 1,
        );
        Some(format!("{uri}:{line}:{column}"))
    };
    locations.filter_map(place).collect()
}

impl GenericLspEngine {
    /// Why an index that covers every change (`status`) is called stale for the item at `params`,
    /// and what to do about it. Waiting does not help. `None` for a server that does not tell which
    /// files its index is older than.
    pub(super) async fn why_stale(&self, status: &Value, params: &Value) -> Option<String> {
        let mut roots = status["roots"].as_array()?.iter();
        if !roots.all(|root| root["outdatedFiles"].is_array()) {
            return None;
        }
        if let Some(outdated) = coverage::outdated(status) {
            return Some(format!("{outdated}. Nothing is deleted before that"));
        }
        let question = json!({
            "textDocument": params["textDocument"],
            "position": params["position"],
            "context": { "includeDeclaration": false },
        });
        let uses = self.send_request("textDocument/references", question);
        let uses = uses.await.map(|answer| places(&answer["result"]));
        let uses = uses.unwrap_or_default();
        let uncompiled = "code that is not compiled here has the name of the item (it is for \
                          another platform or feature, no crate includes it, or a macro has it)";
        if !uses.is_empty() {
            let uses = format!("{} use(s) are left: {}", uses.len(), uses.join(", "));
            return Some(format!("{uncompiled}, and {uses}"));
        }
        // Nor does it say which of these it is.
        Some(format!(
            "it may still be used. Either {uncompiled}, or there is a source that Rust \
             Intelligence cannot read: an `include!` whose path is made by a macro, as with \
             OUT_DIR, or a folder without permission. Look for the name with a text search"
        ))
    }
}

/// The edit of a `ridx/safeDelete` answer, or why nothing may be deleted: the refusal's reason
/// (`used`, `traitItem`, `moduleFile`, `notAnItem`, `unknownSymbol`, `unlocatedUses`, ...) with
/// the uses left, and what a reason whose code alone says too little means.
pub fn safe_delete_outcome(answer: &Value) -> Result<Value> {
    if let Some(err) = answer.get("error") {
        anyhow::bail!(
            "ridx/safeDelete failed: {}",
            err.get("message")
                .and_then(Value::as_str)
                .unwrap_or("request failed")
        );
    }
    let result = answer.get("result").unwrap_or(&Value::Null);
    if let Some(edit) = result.get("edit").filter(|e| e.is_object()) {
        return Ok(edit.clone());
    }
    if result.get("refused").and_then(Value::as_bool) == Some(true) {
        let reason = result
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("refused");
        let uses = places(&result["remainingUses"]);
        let lacking = result.get("targets").and_then(super::coverage::describe);
        let why = match (reason, lacking) {
            ("notIndexed", Some(lacking)) => format!(
                ": the index has no data for {}, and the name stands in that code, so the item \
                 may still be used",
                lacking.targets
            ),
            _ => refusal_explained(reason)
                .map(|why| format!(": {why}"))
                .unwrap_or_default(),
        };
        if uses.is_empty() {
            anyhow::bail!("not deleted ({reason}){why}");
        }
        let then = if why.is_empty() { ":" } else { ";" };
        anyhow::bail!(
            "not deleted ({reason}){why}{then} {} {}: {}",
            uses.len(),
            if reason == "notIndexed" {
                "place(s) with the name"
            } else {
                "use(s) left"
            },
            uses.join(", ")
        );
    }
    Err(anyhow!(
        "ridx/safeDelete answered neither an edit nor a refusal: {result}"
    ))
}
