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
use serde_json::Value;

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
        "containsImpl" => "the module holds an impl that code elsewhere may need",
        _ => return None,
    })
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
        let uses: Vec<String> = result
            .get("remainingUses")
            .and_then(Value::as_array)
            .map(|uses| {
                uses.iter()
                    .filter_map(|l| {
                        let uri = l.get("uri")?.as_str()?;
                        let start = l.pointer("/range/start")?;
                        Some(format!(
                            "{uri}:{}:{}",
                            start.get("line")?.as_u64()? + 1,
                            start.get("character")?.as_u64()? + 1
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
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
