/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What the index of a root lacks however long one waits: targets that it has no data for (#2411),
//! and the text of now of files whose crate does not compile.
//!
//! `ridx/status` calls a root indexed once the crates that compiled are in its index. A target
//! behind a crate that does not compile is left out, and its uses are missing from an answer that
//! looks whole. ridx names such targets in `notIndexed` of each root since 0.6.0. A crate that
//! compiled before keeps the index of then, and `outdatedFiles` names its files that changed.

use prod_code_protocol::readiness::{Busy, NotIndexed};
use serde::Deserialize;
use serde_json::Value;
use std::path::Path;
use std::time::Duration;
use tokio::sync::broadcast::{Receiver, error::TryRecvError};

use crate::engine::GenericLspEngine;

use super::lacking::{below_root, listed};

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

/// The note for `method`'s answer: what `early` says, if anything, and what waiting does not bring
/// into an index of `status`.
pub(super) fn note_for(method: &str, status: &Value, early: Option<String>) -> Option<Busy> {
    let targets = lists_uses(method).then(|| missing(status)).flatten();
    let outdated = goes_by_types(method).then(|| outdated(status)).flatten();
    let early = match (early, outdated) {
        (Some(early), Some(outdated)) => Some(format!("{early}. {outdated}")),
        (early, outdated) => early.or(outdated),
    };
    noted(targets, early)
}

fn noted(targets: Option<NotIndexed>, early: Option<String>) -> Option<Busy> {
    let Some(targets) = targets else {
        return early.map(Busy::early);
    };
    Some(Busy {
        early,
        ..Busy::not_indexed(targets)
    })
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

/// Whether the answer to `method` can hang on the type of an expression, which the index alone
/// knows. Items are found by the text of now.
fn goes_by_types(method: &str) -> bool {
    !matches!(
        method,
        "workspace/symbol"
            | "ridx/modulePath"
            | "textDocument/prepareTypeHierarchy"
            | "typeHierarchy/supertypes"
    )
}

/// The files of which an index has an older text, because a crate does not compile. One that has
/// changed again since is about to be compiled.
pub(super) fn outdated(status: &Value) -> Option<String> {
    let (mut files, mut unnamed) = (Vec::new(), 0);
    for root in status["roots"].as_array()? {
        let changed = below_root(root, &root["changedFiles"]);
        let all = below_root(root, &root["outdatedFiles"]);
        let count = root["outdatedFileCount"].as_u64().unwrap_or_default() as usize;
        unnamed += count.saturating_sub(all.len());
        files.extend(all.into_iter().filter(|file| !changed.contains(file)));
    }
    (!files.is_empty()).then(|| {
        format!(
            "The index still has an older text of {}, since the crate or one that it needs does \
             not compile. What hangs on a type that changed there can be wrong or missing until \
             the errors are fixed",
            listed(&files, files.len() + unnamed)
        )
    })
}

/// The warnings among the messages in `said`.
fn warnings(said: &mut Receiver<String>) -> Vec<String> {
    let mut warnings = Vec::new();
    loop {
        let message = match said.try_recv() {
            Ok(message) => message,
            Err(TryRecvError::Lagged(_)) => continue,
            Err(TryRecvError::Empty | TryRecvError::Closed) => return warnings,
        };
        let message: Value = serde_json::from_str(&message).unwrap_or_default();
        if message["method"] == "window/showMessage" && message["params"]["type"] == 2 {
            warnings.extend(message["params"]["message"].as_str().map(str::to_string));
        }
    }
}

impl GenericLspEngine {
    /// The note for a rename that has its answer. ridx changes the uses in code that it does not
    /// compile as far as names tell, and names the places that it left in warnings right behind the
    /// answer (`said`). They stand for the targets that `busy` names. When there are none, nothing
    /// is missing.
    pub(crate) async fn note_of_rename(
        &self,
        said: &mut Receiver<String>,
        busy: Option<Busy>,
    ) -> Option<Busy> {
        // ridx writes them before it takes another message, so they are here with this answer.
        let limit = Duration::from_secs(1);
        let _ = tokio::time::timeout(limit, self.ridx_status(limit)).await;
        let left = warnings(said);
        let left = (!left.is_empty()).then(|| NotIndexed {
            left: Some(left.join(" ")),
            ..NotIndexed::default()
        });
        noted(left, busy.and_then(|busy| busy.early))
    }
}

/// The targets of a list in the shape of `notIndexed`, with their reasons.
pub(super) fn describe(targets: &Value) -> Option<NotIndexed> {
    named(entries(targets).collect())
}

fn entries(targets: &Value) -> impl Iterator<Item = Target> {
    let targets = targets.as_array().into_iter().flatten();
    targets.filter_map(|entry| Target::deserialize(entry).ok())
}

/// The missing targets of every root, those with the same cause together.
fn missing(status: &Value) -> Option<NotIndexed> {
    let roots = status.get("roots").and_then(Value::as_array);
    let targets = roots
        .into_iter()
        .flatten()
        .filter_map(|root| root.get("notIndexed"))
        .flat_map(entries);
    named(targets.collect())
}

/// The targets of `package` that some code keeps out of an index of `status`, those that can hold
/// `file`, a path below the package.
pub(super) fn missing_of(status: &Value, package: &str, file: &Path) -> Option<NotIndexed> {
    let folder = file.components().next()?.as_os_str().to_str();
    // By the folders that Cargo looks for them in.
    let own = match folder {
        Some("tests") => Some("test"),
        Some("examples") => Some("example"),
        Some("benches") => Some("bench"),
        Some("build.rs") => Some("custom-build"),
        _ => None,
    };
    let holds = |target: &Target| match own {
        Some(kind) => target.kind == kind,
        None => !["test", "example", "bench", "custom-build"].contains(&target.kind.as_str()),
    };
    let roots = status["roots"].as_array()?.iter();
    let kept_out = |target: &Target| {
        let reasons = ["doesNotCompile", "dependency", "buildScript", "platform"];
        target.package == package && reasons.contains(&target.reason.as_str()) && holds(target)
    };
    let targets = roots.flat_map(|root| entries(&root["notIndexed"]));
    named(targets.filter(kept_out).collect())
}

fn named(targets: Vec<Target>) -> Option<NotIndexed> {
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
    Some(NotIndexed {
        targets: text,
        mendable,
        left: None,
    })
}

#[cfg(test)]
#[path = "coverage_tests.rs"]
mod tests;
