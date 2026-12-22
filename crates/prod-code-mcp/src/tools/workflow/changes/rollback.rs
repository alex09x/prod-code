/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Taking a change set back. Edits made since then stay: a file that changed elsewhere gets only
//! the lines of the change set back, and one that changed in the same place is a conflict.

use super::checkpoints::{Checkpoint, Saved, restore_mode};
use super::engine::between;
use super::spans::{Snapshot, Span};
use super::{Change, Effect, patch, paths};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::path::Path;

/// What a rollback does, worked out before the first write.
#[derive(Debug, Default)]
pub(in super::super) struct Rollback {
    pub changes: Vec<Change>,
    /// Each file with its `state`: `restored`, `merged` when later edits stay, `already` when it
    /// is as it was before, or `conflict` with the `reason`.
    pub files: Vec<Value>,
    pub conflicts: usize,
    modes: Vec<(String, Option<u32>)>,
}

enum Undo {
    Change(Box<Change>, &'static str),
    Already,
}

/// `only` names the files to take back, by either path of a move; without it all of them.
pub(super) fn plan(root: &Path, checkpoint: &Checkpoint, only: &[String]) -> Result<Rollback> {
    let root = paths::resolve_root(root)?;
    let named = |file: &Saved| {
        only.is_empty()
            || only
                .iter()
                .any(|path| *path == file.path || Some(path) == file.to.as_ref())
    };
    for path in only {
        ensure!(
            checkpoint
                .files
                .iter()
                .any(|file| *path == file.path || Some(path) == file.to.as_ref()),
            "checkpoint {} does not hold {path}",
            checkpoint.id
        );
    }
    let mut rollback = Rollback::default();
    for file in checkpoint.files.iter().filter(|file| named(file)) {
        let (state, reason) = match undo(&root, file) {
            Ok(Undo::Change(change, state)) => {
                if file.effect == Effect::Delete {
                    rollback.modes.push((file.path.clone(), file.mode));
                }
                rollback.changes.push(*change);
                (state, None)
            }
            Ok(Undo::Already) => ("already", None),
            Err(error) => {
                rollback.conflicts += 1;
                ("conflict", Some(format!("{error:#}")))
            }
        };
        let mut report = json!({"path":file.path,"state":state});
        if let Some(to) = &file.to {
            report["from"] = json!(to);
        }
        if let Some(reason) = reason {
            report["reason"] = json!(reason);
        }
        rollback.files.push(report);
    }
    Ok(rollback)
}

impl Rollback {
    /// Puts back what a write of text alone does not.
    pub fn finish(&self, root: &Path) {
        for (path, mode) in &self.modes {
            restore_mode(&root.join(path), *mode);
        }
    }
}

fn undo(root: &Path, saved: &Saved) -> Result<Undo> {
    let path = &saved.path;
    let is_free = |rel: &str| paths::absent(root, rel).is_ok();
    match saved.effect {
        Effect::Modify => {
            let file = Change::existing(root, path)?;
            if file.before == saved.before {
                return Ok(Undo::Already);
            }
            text_back(file, saved)
        }
        Effect::Create => {
            if is_free(path) {
                return Ok(Undo::Already);
            }
            let mut file = Change::existing(root, path)?;
            ensure!(
                file.before == saved.after,
                "it was edited after the change set created it"
            );
            file.effect = Effect::Delete;
            file.after = None;
            Ok(Undo::Change(Box::new(file), "restored"))
        }
        Effect::Delete => {
            if !is_free(path) {
                let file = Change::existing(root, path)?;
                ensure!(
                    file.before == saved.before,
                    "another file is at the path of the deleted one"
                );
                return Ok(Undo::Already);
            }
            let mut file = Change::created(root, path)?;
            let text = saved.before.clone().unwrap_or_default();
            file.spans = vec![Span {
                start: 0,
                end: 0,
                text: text.clone(),
            }];
            file.after = Some(text);
            Ok(Undo::Change(Box::new(file), "restored"))
        }
        Effect::Move => {
            let to = saved.to.as_deref().context("the move has no destination")?;
            if is_free(to) {
                let file = Change::existing(root, path)?;
                ensure!(
                    file.base_sha256() == saved.base_sha256,
                    "it was edited after it was moved back"
                );
                return Ok(Undo::Already);
            }
            ensure!(is_free(path), "another file is at the path it moved from");
            let file = Change::existing(root, to)?;
            let mut undo = if saved.before.is_none() {
                ensure!(
                    file.base_sha256() == saved.base_sha256,
                    "it was edited after the move"
                );
                Undo::Change(Box::new(file), "restored")
            } else {
                text_back(file, saved)?
            };
            if let Undo::Change(change, _) = &mut undo {
                change.effect = Effect::Move;
                change.to = Some(path.clone());
            }
            Ok(undo)
        }
    }
}

/// `file` with the text of the change set taken back: whole, or line by line when the file was
/// edited since.
fn text_back(mut file: Change, saved: &Saved) -> Result<Undo> {
    let (Some(before), Some(after)) = (&saved.before, &saved.after) else {
        bail!("the checkpoint has no text for it");
    };
    let now = file.text()?.to_string();
    if now == *after {
        file.set_spans(between(&now, before))?;
        return Ok(Undo::Change(Box::new(file), "restored"));
    }
    let mut diff = similar::TextDiff::from_lines(after, before)
        .unified_diff()
        .context_radius(3)
        .header("a/file", "b/file")
        .to_string();
    if diff.is_empty() {
        // Only moved, and edited since: the edits go back with it.
        return Ok(Undo::Change(Box::new(file), "merged"));
    }
    if !diff.ends_with('\n') {
        diff.push('\n');
    }
    let patches = patch::parse(&diff)?;
    let spans = patches[0]
        .spans(&file.path, &Snapshot::new(&file.path, &now), &now)
        .context("later edits are in the same place")?;
    file.set_spans(spans)?;
    Ok(Undo::Change(Box::new(file), "merged"))
}
