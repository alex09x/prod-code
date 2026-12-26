/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! Reading `ridx/status`: whether an index answer is final, or why it cannot be yet.

use serde_json::Value;

/// Why an index answer may not cover the latest saved changes: a root still being rebuilt, or
/// one with changes reported to ridx that its loaded index does not cover yet
/// (`pendingChanges`, set as soon as ridx is told of a change, before a rebuild starts).
///
/// A root that is not indexed reads one of two ways: a build is running for it (waiting is
/// right), or none is (nothing changes by waiting; the text says so and names the action).
pub fn index_building(status: &Value) -> Option<String> {
    index_behind(status, &[])
}

/// [`index_building`], for a caller that has just started the build of the roots named in
/// `started`: such a root is described as starting, not as idle. Any other root is not.
pub fn index_behind(status: &Value, started: &[String]) -> Option<String> {
    let roots = status.get("roots")?.as_array()?;
    if roots.is_empty() {
        // Before ridx has queued the workspace folders it was given.
        return Some("ridx has not taken up the workspace yet".to_string());
    }
    roots.iter().find_map(|root| {
        let raw = root.get("root").and_then(Value::as_str).unwrap_or("?");
        let name = root_label(raw);
        let name = name.as_str();
        let flag = |key: &str| root.get(key).and_then(Value::as_bool) == Some(true);
        let behind = if root.get("indexed").and_then(Value::as_bool) != Some(true) {
            unbuilt_state(root, name, started.iter().any(|s| s == raw))
        } else if flag("building") {
            format!("the ridx index of {name} is being rebuilt")
        } else if flag("pendingChanges") {
            format!("the ridx index of {name} does not cover the latest changes yet")
        } else {
            return None;
        };
        // The error of the run being replaced says why the next one may fail the same way
        // (a build script that cannot run on this node, a dependency it cannot fetch).
        Some(match failure_of(root) {
            Some(error) => format!("{behind}; its last build failed: {error}"),
            None => behind,
        })
    })
}

/// Why the last run of `root` failed. The log of that run is named below the root, not by the path
/// that it has on the node.
fn failure_of(root: &Value) -> Option<String> {
    let error = root.get("error").and_then(Value::as_str)?;
    let error = error.strip_prefix("ridx index failed: ").unwrap_or(error);
    let base = root["root"].as_str().unwrap_or("?").trim_end_matches('/');
    Some(error.replace(&format!("{base}/"), ""))
}

/// Whether every root of a `ridx/status` result has an index to answer from.
pub(super) fn is_loaded(status: &Value) -> bool {
    let roots = status.get("roots").and_then(Value::as_array);
    roots.is_some_and(|roots| !roots.is_empty() && roots.iter().all(|r| r["indexed"] == true))
}

/// Whether ridx is compiling the open documents' text of any root (`sessionIndex.building`).
pub fn compiling_buffers(status: &Value) -> bool {
    let roots = status.get("roots").and_then(Value::as_array);
    roots.into_iter().flatten().any(|root| {
        root.pointer("/sessionIndex/building")
            .and_then(Value::as_bool)
            == Some(true)
    })
}

/// How a root is named in a message: its last path component, never the full path, so a root
/// under a home directory does not put that path into an error a caller may publish.
pub fn root_label(root: &str) -> String {
    let trimmed = root.trim_end_matches(['/', '\\']);
    match trimmed.rsplit(['/', '\\']).next() {
        Some(last) if !last.is_empty() => last.to_string(),
        _ => "workspace".to_string(),
    }
}

/// A root with no index: building for the first time, just started, or idle.
fn unbuilt_state(root: &Value, name: &str, just_started: bool) -> String {
    let flag = |key: &str| root.get(key).and_then(Value::as_bool) == Some(true);
    let wait = "a first index of a large workspace takes a minute or two";
    if flag("building") {
        let ran = root
            .get("buildingForMs")
            .and_then(Value::as_u64)
            .map(|ms| format!(", running for {}s", ms / 1000))
            .unwrap_or_default();
        format!("the ridx index of {name} is being built for the first time{ran} ({wait})")
    } else if flag("pendingChanges") {
        format!(
            "the first ridx index build of {name} is queued but not running yet; ask again in a \
             moment, and if it stays so, retry once, then restart or reload the workspace"
        )
    } else if just_started {
        format!("the ridx index build of {name} was just started ({wait})")
    } else {
        format!(
            "the ridx index of {name} is not built and no build is running for it, so waiting \
             will not help; retry once, then restart or reload the workspace"
        )
    }
}

/// Navigation a loaded index may answer while a rebuild runs, with a note that the answer is not
/// final (#2101): where a name is declared and what it is. A position it gives is checked
/// against the current source by whoever uses it. Uses (references, implementations, callers)
/// are what refactorings write their edits from, and an edit tool applies before it reads a
/// note, so those wait for an index that covers every change. Only a question that says it is for
/// reading ([`prod_code_protocol::readiness::READING_MEMBER`]) can get them before.
pub fn may_answer_from_loaded_index(method: &str) -> bool {
    matches!(
        method,
        "textDocument/definition"
            | "textDocument/declaration"
            | "textDocument/typeDefinition"
            | "textDocument/hover"
            | "textDocument/documentSymbol"
            | "workspace/symbol"
    )
}

/// The note for an answer from a loaded index that does not cover the latest changes yet: every
/// root has an index (`indexed`), none failed, and at least one is rebuilding or has changes not
/// indexed. It names how many files changed and the first of them (`changedFiles`,
/// `changedFileCount`, `buildingForMs`, ridx 0.3.18), so the caller can tell whether the answer
/// touches them. A root not built yet gives no note: there is nothing to answer from.
pub fn loaded_index_busy(
    status: &Value,
    waited: std::time::Duration,
) -> Option<prod_code_protocol::readiness::Busy> {
    let roots = status.get("roots")?.as_array()?;
    if !is_loaded(status) {
        return None;
    }
    let flag = |root: &Value, key: &str| root.get(key).and_then(Value::as_bool) == Some(true);
    let behind = roots
        .iter()
        .find(|root| flag(root, "building") || flag(root, "pendingChanges"))?;
    let name = behind.get("root").and_then(Value::as_str).unwrap_or("");
    let changed: Vec<String> = behind
        .get("changedFiles")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|file| {
            let relative = file.strip_prefix(name).unwrap_or(file);
            relative.trim_start_matches('/').to_string()
        })
        .collect();
    let count = behind
        .get("changedFileCount")
        .and_then(Value::as_u64)
        .unwrap_or(changed.len() as u64);
    let message = (count > 0).then(|| {
        let shown: Vec<&str> = changed.iter().take(3).map(String::as_str).collect();
        let listed = match (shown.is_empty(), count as usize > shown.len()) {
            (true, _) => String::new(),
            (false, true) => format!(": {}, ...", shown.join(", ")),
            (false, false) => format!(": {}", shown.join(", ")),
        };
        format!("answered from the loaded index; {count} changed file(s) not in it yet{listed}")
    });
    let for_ms = behind
        .get("buildingForMs")
        .and_then(Value::as_u64)
        .unwrap_or(waited.as_millis() as u64);
    Some(prod_code_protocol::readiness::Busy {
        title: if flag(behind, "building") {
            "rebuilding its index".to_string()
        } else {
            "taking up changes".to_string()
        },
        message: message.or_else(|| Some("answered from the loaded index".to_string())),
        percentage: None,
        for_ms,
        unreported: false,
        not_indexed: None,
        early: None,
    })
}

/// How long a question waits for a ridx index to catch up before it is answered with how far
/// the index got. Shorter than the share a client gives one lookup of a batch (about 20 s), so
/// the caller reads why instead of its own bare timeout (#2090-#2093).
pub const RIDX_GATE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Renames need a fresh index. Give them the configured wait (at most 30 s),
/// while ordinary navigation can use the loaded index after the shorter gate.
pub(super) fn gate_wait(method: &str, configured: std::time::Duration) -> std::time::Duration {
    if method == "textDocument/rename" {
        configured.min(std::time::Duration::from_secs(30))
    } else {
        configured.min(RIDX_GATE_WAIT)
    }
}

#[test]
fn rename_can_wait_for_a_rebuild_without_extending_navigation() {
    use std::time::Duration;
    let wait = Duration::from_secs(30);
    assert_eq!(gate_wait("textDocument/rename", wait), wait);
    assert_eq!(gate_wait("textDocument/definition", wait), RIDX_GATE_WAIT);
    assert_eq!(
        gate_wait("textDocument/rename", Duration::ZERO),
        Duration::ZERO
    );
}

/// Why an index answer of a `ridx/status` result cannot become final by waiting: a root whose
/// last build failed, or a status without its `roots`. A root not built yet is not a failure:
/// [`index_building`] waits for it.
///
/// The changes stay pending after a run that failed. ridx starts the next run in the step that
/// records another change, so while it builds nothing, nothing is on its way.
pub fn index_failure(status: &Value) -> Option<String> {
    let Some(roots) = status.get("roots").and_then(Value::as_array) else {
        return Some("ridx/status lists no roots".to_string());
    };
    roots.iter().find_map(|root| {
        let name = root_label(root.get("root").and_then(Value::as_str).unwrap_or("?"));
        // The error is the last finished run's, kept while a new run builds: that run is being
        // replaced, and [`index_building`] waits.
        if root.get("building").and_then(Value::as_bool) == Some(true) {
            return None;
        }
        failure_of(root).map(|error| format!("the ridx index of {name} failed: {error}"))
    })
}
