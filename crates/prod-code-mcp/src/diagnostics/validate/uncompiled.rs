/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Files that a refactoring changes although nothing that is compiled on the node has them: code
//! for another platform or feature, or of a target without an index.
//!
//! Rust Intelligence changes the uses in them too since 0.6.0. The compiler says nothing about such
//! a file, and one of them had the whole change refused. When the files that are compiled pass, so
//! does the change, and the answer names those that were not checked.

use anyhow::Result;
use prod_code_protocol::readiness::Busy;
use serde_json::json;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use super::baseline::close;
use super::batch::validate_texts_with_budget;
use super::budget::{INCOMPLETE, ValidationBudget};
use super::moved::Moved;
use super::unreached::UNREACHED;
use crate::diagnostics::filter::UNLINKED_FILE;
use crate::diagnostics::parse::parse_items;
use crate::diagnostics::platform::platform_excluded_report;
use crate::diagnostics::reexport::display;
use crate::diagnostics::syntax::{ensure_source_file, is_parser_validated_file};
use crate::diagnostics::types::DiagnosticsReport;
use crate::session::{LspSession, record_indexing_note};

#[cfg(test)]
#[path = "uncompiled_tests.rs"]
mod tests;

/// How many files a note names.
const NAMED_AT_MOST: usize = 5;

/// A change to check before it is written.
pub(super) struct Proposal<'a> {
    pub remote: SocketAddr,
    pub root: &'a Path,
    pub edits: &'a [(PathBuf, String)],
    pub also_check: &'a [PathBuf],
    /// The new path of each file that moves, with the one that it has on disk.
    pub moved: &'a [(PathBuf, PathBuf)],
}

fn is_rust(file: &Path) -> bool {
    file.extension().is_some_and(|ext| ext == "rs")
}

/// Whether nothing knows what `file` is: a piece of source that an `include!` takes in, say.
fn is_of_no_language(file: &Path) -> bool {
    crate::lang::language_id_for_path(file) == "plaintext"
        && !is_parser_validated_file(file)
        && ensure_source_file(file).is_err()
}

/// Whether Rust Intelligence says so of a text that no crate includes, or of a test that Cargo is
/// not known to build, or the node of one whose library does not compile.
pub(crate) fn says_no_crate(error: &str) -> bool {
    ["notInAnyCrate", "targetUnresolved", UNREACHED]
        .iter()
        .any(|reason| error.contains(reason))
}

fn is_in_no_crate(report: &DiagnosticsReport) -> bool {
    report.items.iter().any(|item| match item.code.as_deref() {
        Some(UNLINKED_FILE) => true,
        Some(INCOMPLETE) => says_no_crate(&item.message),
        _ => false,
    })
}

const UNCOMPILED: &str = "not checked: nothing that is compiled on this node has this file";

/// Of a piece of source that has no place in a check of its own.
const PIECE: &str = "not checked: the analyzer takes only `.rs` files";

const WHY_UNCOMPILED: &str = "Nothing that is compiled on this node has that code: it is for \
                              another platform or feature, or of a target without an index";

const WHY_PIECES: &str = "The analyzer takes only `.rs` files. Where compiled code includes one of \
                          the others, the check read the text that it has on disk";

/// What stands under the answer of a tool whose check could not look at `files`.
fn note(files: &[String], why: &str) -> String {
    let named: Vec<&str> = files
        .iter()
        .take(NAMED_AT_MOST)
        .map(String::as_str)
        .collect();
    let more = files.len() - named.len();
    let more = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    format!("Not checked: {}{more}. {why}", named.join(", "))
}

impl Proposal<'_> {
    pub(super) async fn check(&self, budget: &ValidationBudget) -> Result<Vec<DiagnosticsReport>> {
        let is_rust_change = self.edits.iter().any(|(file, _)| is_rust(file));
        let is_left = |file: &Path| is_rust_change && is_of_no_language(file);
        let (remote, root) = (self.remote, self.root);
        let moved = Moved::new(root, self.edits, self.moved);
        let known = self.edits.iter().filter(|(file, _)| !is_left(file));
        let checked = |(file, text): &(PathBuf, String)| {
            let moved = moved.as_ref();
            let checked = moved.and_then(|moved| moved.for_the_check(root, file, text));
            (file.clone(), checked.unwrap_or_else(|| text.clone()))
        };
        let mut known: Vec<(PathBuf, String)> = known.map(checked).collect();
        let own = known.len();
        known.extend(moved.iter().flat_map(Moved::taken_in));
        let others = self.also_check.iter().filter(|file| !is_left(file));
        let others: Vec<PathBuf> = others.cloned().collect();
        let reports =
            validate_texts_with_budget(remote, root, &known, &others, self.moved, budget).await?;
        let mut reports = reports;
        let taken_in: Vec<DiagnosticsReport> = reports.drain(own..known.len()).collect();
        let mut reports = reports.into_iter();
        // One for each edit, in their order, and then those of the other files.
        let files = || {
            self.edits
                .iter()
                .map(|(file, _)| file)
                .chain(self.also_check)
        };
        let mut all = Vec::with_capacity(self.edits.len() + self.also_check.len());
        let mut pieces = Vec::new();
        for file in files() {
            if is_left(file) {
                pieces.push(display(root, file));
                all.push(platform_excluded_report(&display(root, file), PIECE));
            } else {
                all.extend(reports.next());
            }
        }
        all.extend(taken_in);
        if let Some(moved) = &moved {
            for (file, report) in files().zip(&mut all) {
                moved.set_aside_reads(root, file, report);
                if let Some(why) = moved.why_unchecked(root, file, report) {
                    anyhow::bail!("{why}");
                }
            }
        }
        let uncompiled = self.excuse(&mut all, budget).await;
        if let Some(moved) = moved {
            // It reads the sources of the whole checkout.
            let left = tokio::task::spawn_blocking(move || moved.left_behind());
            for left in left.await.unwrap_or_default() {
                match all.iter_mut().find(|report| report.file == left.file) {
                    Some(report) => {
                        report.errors += left.errors;
                        report.items.extend(left.items);
                    }
                    None => all.push(left),
                }
            }
        }
        for (files, why) in [(pieces, WHY_PIECES), (uncompiled, WHY_UNCOMPILED)] {
            if !files.is_empty() {
                record_indexing_note(root, &Busy::early(note(&files, why)));
            }
        }
        Ok(all)
    }

    /// Takes back what stands against files that nothing compiles here, and names them. Files that
    /// are compiled have to vouch for them: a change of nothing else stays refused.
    async fn excuse(
        &self,
        reports: &mut [DiagnosticsReport],
        budget: &ValidationBudget,
    ) -> Vec<String> {
        let is_checked = |report: &DiagnosticsReport| {
            report.is_platform_excluded().is_none()
                && !report
                    .items
                    .iter()
                    .any(|item| matches!(item.code.as_deref(), Some(UNLINKED_FILE | INCOMPLETE)))
        };
        let outside: Vec<usize> = (0..reports.len())
            .filter(|&at| is_in_no_crate(&reports[at]))
            .collect();
        let mut edited = self.edits.iter().zip(&*reports);
        let vouched = edited.any(|((file, _), report)| is_rust(file) && is_checked(report));
        if outside.is_empty() || !vouched {
            return Vec::new();
        }
        let before = self.outside_before(&outside, budget).await;
        let mut named = Vec::new();
        for at in outside {
            if self
                .edits
                .get(at)
                .is_some_and(|(file, _)| !before.contains(&file.as_path()))
            {
                continue;
            }
            reports[at] = platform_excluded_report(&reports[at].file, UNCOMPILED);
            if !named.contains(&reports[at].file) {
                named.push(reports[at].file.clone());
            }
        }
        named
    }

    /// Which of the edited files at `outside` were in no crate before the change either. A change
    /// can cut off a file that was compiled, and a new one can be one that nothing declares.
    async fn outside_before(&self, outside: &[usize], budget: &ValidationBudget) -> Vec<&Path> {
        let saved = |(file, _): &'_ (PathBuf, String)| {
            let moved = self.moved.iter().find(|(to, _)| to == file);
            let from = moved.map_or(file, |(_, from)| from);
            let text = std::fs::read_to_string(self.root.join(from)).ok()?;
            Some((from.clone(), text))
        };
        let edits = outside.iter().filter_map(|&at| self.edits.get(at));
        let files: Vec<_> = edits
            .filter_map(|edit| Some((edit.0.as_path(), saved(edit)?)))
            .collect();
        let Some((_, (first, _))) = files.first() else {
            return Vec::new();
        };
        let session = LspSession::open_for_validation(self.remote, self.root, Some(first));
        let session = budget.run(budget.session, "opening the saved files", session);
        let Ok(mut session) = session.await else {
            return Vec::new();
        };
        let mut before = Vec::new();
        for (file, (from, text)) in &files {
            if self.is_outside(&mut session, from, text, budget).await {
                before.push(*file);
            }
        }
        close(session, "the saved files", budget).await;
        before
    }

    async fn is_outside(
        &self,
        session: &mut LspSession,
        file: &Path,
        text: &str,
        budget: &ValidationBudget,
    ) -> bool {
        let Ok(uri) = session.open_text(file, text).await else {
            return false;
        };
        let answer = budget.query(
            session,
            file,
            "textDocument/diagnostic",
            json!({ "textDocument": { "uri": uri } }),
            budget.diagnostic_for(file),
        );
        match answer.await {
            Ok(result) => is_in_no_crate(&parse_items(&display(self.root, file), &result)),
            Err(error) => says_no_crate(&format!("{error:#}")),
        }
    }
}
