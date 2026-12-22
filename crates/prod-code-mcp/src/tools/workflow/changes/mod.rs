/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A change set: the edits of one preview, resolved against one reading of the files, reviewed
//! as one diff and written by one apply.
//!
//! Callers of [`write`] must hold the workspace writer and mutation gates for the checkout. The
//! prechecks detect content and files that changed before writing starts. They cannot stop another
//! program from writing between the check and the replacement. The files are written by
//! [`crate::refactor::apply_workspace_edit`], which puts everything back when a step fails; no
//! crash-safe atomicity is promised.

mod build;
mod change;
mod checkpoints;
mod code;
mod decl;
mod doc;
mod engine;
mod handle;
mod import_list;
mod imports;
mod outline;
mod patch;
mod paths;
mod placed;
mod placing;
mod prepared;
mod read;
mod request;
mod rollback;
mod spans;
mod symbol;

#[cfg(test)]
#[path = "block_tests.rs"]
mod block_tests;
#[cfg(test)]
mod import_tests;
#[cfg(test)]
mod patch_tests;
#[cfg(test)]
mod symbol_tests;
#[cfg(test)]
mod tests;

pub(super) use change::Change;
pub(super) use checkpoints::Checkpoints;
pub(super) use placed::Servers;
pub(super) use prepared::PreparedFile;
pub(super) use read::read;
pub(super) use request::Request;
pub(super) use rollback::Rollback;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

const MAX_FILES: usize = 32;
const MAX_EDITS: usize = 128;
const MAX_TEXT_BYTES: usize = 64 * 1024;
/// The most diff text a preview returns. A larger file is named with its line counts.
const MAX_DIFF_BYTES: usize = 128 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Effect {
    Modify,
    Create,
    Delete,
    Move,
}

/// One line of the report: a path and what happens to it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(super) struct Summary {
    pub path: String,
    pub effect: Effect,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    pub added: usize,
    pub removed: usize,
}

#[derive(Debug, Serialize)]
pub(super) struct Preview {
    pub diff: String,
    pub files: Vec<PreparedFile>,
    pub changes: Vec<Summary>,
    /// Set when a diff was too long to show.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// The whole text of every file as the change leaves it, for the analyzers.
    #[serde(skip)]
    pub texts: Vec<(String, String)>,
}

/// The edits of `request` in one form, and what a refactoring among them warned about. This is
/// the part that asks language servers.
pub(super) async fn place(
    servers: &Servers<'_>,
    root: &Path,
    request: &Request,
) -> Result<(Vec<placed::Placed>, Vec<String>)> {
    placed::place(Some(servers), root, &request.edits).await
}

/// The preview of a request that needs no language server.
#[cfg(test)]
pub(super) fn preview(root: &Path, request: &Request) -> Result<Preview> {
    use futures_util::FutureExt as _;
    let (placed, _) = placed::place(None, root, &request.edits)
        .now_or_never()
        .expect("nothing to wait for")?;
    prepare(root, &placed, request.patch.as_deref())
}

/// The diff and the prepared files of a change set. Nothing is written.
pub(super) fn prepare(
    root: &Path,
    placed: &[placed::Placed],
    patch: Option<&str>,
) -> Result<Preview> {
    let root = paths::resolve_root(root)?;
    let changes = build::changes(&root, placed, patch)?;
    let mut preview = Preview {
        diff: String::new(),
        files: changes.iter().map(PreparedFile::of).collect(),
        changes: Vec::new(),
        truncated: false,
        texts: Vec::new(),
    };
    for change in changes {
        let (diff, summary) = (change.diff(), change.summary());
        if preview.diff.len() + diff.len() > MAX_DIFF_BYTES {
            preview.truncated = true;
            preview.diff.push_str(&format!(
                "# {}: +{} -{} lines, too long to show\n",
                summary.path, summary.added, summary.removed
            ));
        } else {
            preview.diff.push_str(&diff);
        }
        preview.changes.push(summary);
        if let Some(text) = change.after {
            preview.texts.push((change.to.unwrap_or(change.path), text));
        }
    }
    Ok(preview)
}

/// Prepared files against the checkout as it is now. Any that no longer applies refuses all.
pub(super) fn recheck(root: &Path, files: &[PreparedFile]) -> Result<Vec<Change>> {
    let root = paths::resolve_root(root)?;
    within_limits(
        files.len(),
        files.iter().map(PreparedFile::text_bytes).sum(),
    )?;
    let changes = files
        .iter()
        .map(|file| file.recheck(&root))
        .collect::<Result<Vec<_>>>()?;
    separate(&changes)?;
    Ok(changes)
}

/// What taking the checkpoint back would do. Nothing is written.
pub(super) fn rollback(
    root: &Path,
    checkpoints: &Checkpoints,
    id: &str,
    only: &[String],
) -> Result<Rollback> {
    let rollback = rollback::plan(root, &checkpoints.load(id)?, only)?;
    separate(&rollback.changes)?;
    Ok(rollback)
}

/// Writes checked changes and returns every path touched, both sides of a move included.
pub(super) fn write(root: &Path, changes: &[Change]) -> Result<Vec<String>> {
    let root = paths::resolve_root(root)?;
    let operations: Vec<_> = changes
        .iter()
        .flat_map(|change| change.operations(&root))
        .collect();
    crate::refactor::apply_workspace_edit(&root, &json!({ "documentChanges": operations }))
}

/// How the files are after a write that failed: every one as before, every one as planned, or
/// something else, and the state of each.
pub(super) fn state_after_failure(root: &Path, changes: &[Change]) -> (&'static str, Value) {
    let states: Vec<_> = changes
        .iter()
        .map(|change| (change, change.state(root)))
        .collect();
    let status = if states.iter().all(|(_, state)| *state == "unchanged") {
        "rolled_back"
    } else {
        "not_confirmed"
    };
    let files = states
        .into_iter()
        .map(|(change, state)| json!({"path": change.path, "to": change.to, "state": state}))
        .collect();
    (status, files)
}

fn within_limits(files: usize, text_bytes: usize) -> Result<()> {
    ensure!(
        (1..=MAX_FILES).contains(&files),
        "a change set has 1..={MAX_FILES} files, got {files}"
    );
    ensure!(
        text_bytes <= MAX_TEXT_BYTES,
        "the text of the edits ({text_bytes} bytes) exceeds the {MAX_TEXT_BYTES} byte limit"
    );
    Ok(())
}

/// Each path belongs to one change, and no new file is where another needs a directory.
fn separate(changes: &[Change]) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    for path in changes
        .iter()
        .flat_map(|change| std::iter::once(change.path.as_str()).chain(change.to.as_deref()))
    {
        ensure!(
            seen.insert(path),
            "duplicate file path in the change set: {path}"
        );
    }
    let new: Vec<_> = changes.iter().filter_map(Change::absent).collect();
    for path in &new {
        ensure!(
            !new.iter()
                .any(|above| Path::new(path).starts_with(above) && above != path),
            "{path} needs a directory where the change set puts a file"
        );
    }
    Ok(())
}
