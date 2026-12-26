/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Which checks a set of changed files needs, across the projects and languages of one checkout,
//! and what came of running them. Planning reads files and git's index only: it starts neither a
//! tool nor project code, and no command text comes from the caller.

mod command;
mod contract;
mod dependents;
#[cfg(test)]
mod fixture;
mod named_test;
mod outcome;
mod owner;
mod plan;
mod probe;
mod run;
mod select;
mod targets;
#[cfg(test)]
mod tests;
mod tree;
mod trust;

pub(crate) use outcome::{Outcome, Status};
pub(crate) use plan::{Plan, plan};
pub(crate) use probe::probe;
#[cfg(test)]
pub(crate) use probe::probe_within;
pub(crate) use run::{Limits, run};

use super::VerifyKind;
use serde::Serialize;
use std::collections::BTreeSet;

/// One path a change touched, relative to the checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChangedFile {
    pub path: String,
    /// The path is not there after the change: it was deleted or moved away.
    pub gone: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    /// The packages, files and tests the change reaches, never a whole root project's tests.
    Affected,
    /// Everything in each project that owns a changed file.
    Project,
}

pub(crate) struct Request {
    pub files: Vec<ChangedFile>,
    pub checks: Vec<VerifyKind>,
    pub scope: Scope,
    /// Rust and Go packages that depend on a changed one directly are checked as well.
    pub dependents: bool,
    /// A test-name filter for every test run.
    pub filter: Option<String>,
    /// Paths that edits through this tool have changed, in this change or an earlier one. A
    /// command they configure is not taken from them.
    pub edited: BTreeSet<String>,
}

/// A command that will run, and why.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Check {
    pub id: String,
    #[serde(serialize_with = "label")]
    pub check: VerifyKind,
    pub language: &'static str,
    /// The owning project's directory, `.` for the checkout itself. The command runs there.
    pub project: String,
    /// How much of the project the command covers.
    pub extent: &'static str,
    /// The packages, files or targets it is limited to; empty for a whole project.
    pub targets: Vec<String>,
    /// The tests chosen by file or target. Empty when the runner chooses them itself.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tests: Vec<String>,
    pub tool: String,
    #[serde(skip)]
    pub command: Vec<String>,
    #[serde(rename = "command")]
    pub shown: String,
    pub configured_by: String,
    pub why: String,
    #[serde(skip)]
    pub tools: super::ProjectTools,
    /// Where the node has the tool, once it was asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub available: Option<probe::Availability>,
    /// The node that runs it when the one of its project lacks the tool.
    #[serde(skip)]
    pub node: Option<std::net::SocketAddr>,
}

/// A check that was asked for and does not run.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Skipped {
    #[serde(serialize_with = "label")]
    pub check: VerifyKind,
    pub language: &'static str,
    pub project: String,
    /// `unsupported`, `not_selected` or `refused`.
    pub status: &'static str,
    pub reason: String,
}

fn label<S: serde::Serializer>(kind: &VerifyKind, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(kind.label())
}

/// `command` on one line. A script prod-code brings is named by the tool it runs; in a command the
/// project wrote (`configured`) it is shown as it is.
fn command_line(command: &[String], configured: bool) -> String {
    let own_script = |index: usize| index == 2 && command[0] == "sh" && !configured;
    let words: Vec<String> = command
        .iter()
        .enumerate()
        .map(|(index, word)| {
            if own_script(index) {
                format!("<{} script>", probe::script_tool(word))
            } else if word.is_empty() || word.contains([' ', '"', '\'', '$', ';']) {
                format!("'{}'", word.replace('\'', "'\\''"))
            } else {
                word.clone()
            }
        })
        .collect();
    words.join(" ")
}

/// `project` as it is shown and run in.
fn shown(project: &str) -> String {
    if project.is_empty() { "." } else { project }.to_string()
}
