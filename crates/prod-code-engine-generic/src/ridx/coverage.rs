/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Targets the index of a root has no data for (#2411).
//!
//! `ridx/status` calls a root indexed once the crates that compiled are in its index. A target
//! behind a crate that does not compile is left out, and its uses are missing from an answer that
//! looks whole. ridx names such targets in `notIndexed` of each root since 0.6.0.

use anyhow::Result;
use prod_code_protocol::readiness::{Busy, NotIndexed};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::PathBuf;

use super::uncovered::{Deletion, Lacking};

/// How many targets a note names.
const NAMED_AT_MOST: usize = 6;

/// One entry of `notIndexed`.
#[derive(Deserialize)]
struct Target {
    package: String,
    target: String,
    #[serde(default)]
    kind: String,
    /// Only the unit tests of the target are missing.
    #[serde(default)]
    tests: bool,
    #[serde(default)]
    reason: String,
    /// What to mend first: packages, or the crates that do not build on this platform.
    #[serde(default)]
    needs: Vec<String>,
}

impl Target {
    fn label(&self) -> String {
        let of = format!("`{}` of {}", self.target, self.package);
        match self.kind.as_str() {
            _ if self.tests => format!("the unit tests of {of}"),
            "test" | "example" => format!("the {} {of}", self.kind),
            "bench" => format!("the benchmark {of}"),
            "custom-build" => format!("the build script {of}"),
            _ => of,
        }
    }

    /// Why it is missing, and whether mending the code brings it in.
    fn cause(&self) -> (String, bool) {
        let needs = self.needs.join(", ");
        let does = if self.needs.len() > 1 { "do" } else { "does" };
        match self.reason.as_str() {
            "doesNotCompile" => (format!("{} does not compile", self.package), true),
            "dependency" if !needs.is_empty() => (format!("{needs} {does} not compile"), true),
            "buildScript" if !needs.is_empty() => {
                (format!("the build script of {needs} fails"), true)
            }
            "platform" if !needs.is_empty() => {
                (format!("{needs} {does} not build on this node"), false)
            }
            "leftOut" => ("a normal check never compiles it".to_string(), false),
            // `otherPackage`, `unknown`, and what a later version adds.
            _ => ("the last build did not reach it".to_string(), false),
        }
    }
}

/// The note for `method`'s answer when it lists uses and an index of `status` lacks targets.
pub(super) fn uses_left_out(method: &str, status: &Value) -> Option<Busy> {
    lists_uses(method).then(|| note(status)).flatten()
}

/// Requests whose answer lists uses, which a target without an index may hold too.
fn lists_uses(method: &str) -> bool {
    matches!(
        method,
        "textDocument/references"
            | "textDocument/implementation"
            | "textDocument/rename"
            | "callHierarchy/incomingCalls"
            | "typeHierarchy/subtypes"
    )
}

/// `edit` when the item it deletes at the position of `request` has no use that the index could
/// not know: its name stands nowhere in the sources of the packages it lacks targets of.
pub(super) async fn check_deletion(status: &Value, request: Value, edit: Value) -> Result<Value> {
    let lacking = lacking_packages(status);
    if lacking.is_empty() {
        return Ok(edit);
    }
    let without = note(status).map(|busy| busy.describe()).unwrap_or_default();
    tokio::task::spawn_blocking(move || {
        let Some(item) = Deletion::read(&request, &edit) else {
            anyhow::bail!("{without}, and the item could not be read to look for its name there");
        };
        if let Some(place) = item.named_in(&lacking) {
            anyhow::bail!(
                "{without}, and `{}` stands at {place}, which may be a use. Nothing is deleted",
                item.name
            );
        }
        Ok(edit)
    })
    .await?
}

/// The roots whose index lacks targets, with the packages of those.
fn lacking_packages(status: &Value) -> Vec<Lacking> {
    let roots = status.get("roots").and_then(Value::as_array);
    roots
        .into_iter()
        .flatten()
        .filter_map(|root| {
            let packages: BTreeSet<String> = root
                .get("notIndexed")?
                .as_array()?
                .iter()
                .filter_map(|entry| Some(entry.get("package")?.as_str()?.to_string()))
                .collect();
            let path = PathBuf::from(root.get("root")?.as_str()?);
            (!packages.is_empty()).then_some((path, packages))
        })
        .collect()
}

/// The missing targets of every root, those with the same cause together.
fn note(status: &Value) -> Option<Busy> {
    let targets: Vec<Target> = status
        .get("roots")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|root| root.get("notIndexed").and_then(Value::as_array))
        .flatten()
        .filter_map(|entry| Target::deserialize(entry).ok())
        .collect();
    // The target itself and its unit tests are two entries: the first one says it all.
    let whole = |of: &Target| {
        targets
            .iter()
            .any(|t| !t.tests && t.package == of.package && t.target == of.target)
    };
    let mut causes: Vec<(String, Vec<String>)> = Vec::new();
    let (mut named, mut more, mut mendable) = (0, 0, false);
    for target in targets.iter().filter(|t| !t.tests || !whole(t)) {
        let (cause, mend) = target.cause();
        mendable |= mend;
        if named == NAMED_AT_MOST {
            more += 1;
            continue;
        }
        named += 1;
        match causes.iter_mut().find(|(known, _)| *known == cause) {
            Some((_, labels)) => labels.push(target.label()),
            None => causes.push((cause, vec![target.label()])),
        }
    }
    if named == 0 {
        return None;
    }
    let mut text = causes
        .iter()
        .map(|(cause, labels)| format!("{} ({cause})", labels.join(", ")))
        .collect::<Vec<_>>()
        .join("; ");
    if more > 0 {
        text.push_str(&format!(" and {more} more"));
    }
    Some(Busy::not_indexed(NotIndexed {
        targets: text,
        mendable,
    }))
}

#[cfg(test)]
#[path = "coverage_tests.rs"]
mod tests;
