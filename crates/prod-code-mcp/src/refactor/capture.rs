/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Running a refactoring for its edit alone.
//!
//! Every refactoring writes through [`super::apply_multi_repository_workspace_edit`]. Inside
//! [`capturing`] that function checks the edit as always, keeps it and writes nothing, so the
//! same engine can contribute to a preview of several changes.

use super::ops::{MultiOp, check_multi_ops, multi_operations};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

type Edits = Arc<Mutex<Vec<Value>>>;

tokio::task_local! { static CAPTURED: Edits; }

/// The outcome of `work` and the edits it would have written. `work` must not hand the writing
/// to another task: a task of its own is outside the capture.
pub(crate) async fn capturing<F: Future>(work: F) -> (F::Output, Vec<Value>) {
    let edits = Edits::default();
    let outcome = CAPTURED.scope(Arc::clone(&edits), work).await;
    let edits = std::mem::take(&mut *edits.lock().unwrap_or_else(|e| e.into_inner()));
    (outcome, edits)
}

/// Keeps `edit` when the current work is captured, and says what it would have touched. `None`
/// when it is not, and the edit is to be written.
pub(super) fn take(roots: &[PathBuf], edit: &Value) -> Option<Result<Vec<PathBuf>>> {
    CAPTURED.try_with(|edits| keep(edits, roots, edit)).ok()
}

fn keep(edits: &Edits, roots: &[PathBuf], edit: &Value) -> Result<Vec<PathBuf>> {
    ensure!(
        roots.len() == 1,
        "this refactoring reaches other repositories and cannot be part of a preview"
    );
    let ops = multi_operations(roots, edit)?;
    check_multi_ops(&ops).context("nothing was written")?;
    let mut edits = edits.lock().unwrap_or_else(|e| e.into_inner());
    // A second edit would be of files the first one has changed, which it has not.
    ensure!(
        edits.is_empty(),
        "this refactoring writes in several steps and cannot be part of a preview"
    );
    edits.push(edit.clone());
    Ok(ops
        .into_iter()
        .flat_map(|op| match op {
            MultiOp::Text { root, rel, .. }
            | MultiOp::Create { root, rel, .. }
            | MultiOp::Delete { root, rel, .. } => vec![root.join(rel)],
            MultiOp::Rename {
                from_root,
                from_rel,
                to_root,
                to_rel,
                ..
            } => vec![from_root.join(from_rel), to_root.join(to_rel)],
        })
        .collect())
}
