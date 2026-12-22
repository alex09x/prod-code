/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The changes a request asks for: every edit placed in its file's snapshot, then joined into
//! one change per file.

use super::patch::{self, FilePatch};
use super::request::{Edit, Request};
use super::spans::{Snapshot, Span};
use super::{Change, Effect, MAX_EDITS, paths, separate, within_limits};
use anyhow::{Result, ensure};
use std::path::Path;

/// A change being put together: its file as it was read, and the edits placed in it so far.
struct Draft {
    change: Change,
    spans: Vec<Span>,
    edits: usize,
}

struct Drafts<'r> {
    root: &'r Path,
    drafts: Vec<Draft>,
}

pub(super) fn changes(root: &Path, request: &Request) -> Result<Vec<Change>> {
    ensure!(
        !request.edits.is_empty() || request.patch.is_some(),
        "a preview needs edits or a patch"
    );
    ensure!(
        request.edits.len() <= MAX_EDITS,
        "a preview has at most {MAX_EDITS} edits, got {}",
        request.edits.len()
    );
    let edits = request
        .edits
        .iter()
        .enumerate()
        .map(|(index, value)| Edit::parse(value, index))
        .collect::<Result<Vec<_>>>()?;
    let patches = match &request.patch {
        Some(diff) => patch::parse(diff)?,
        None => Vec::new(),
    };
    let text_bytes = edits.iter().map(Edit::text_bytes).sum::<usize>()
        + patches.iter().map(FilePatch::text_bytes).sum::<usize>();
    let mut drafts = Drafts {
        root,
        drafts: Vec::new(),
    };
    for edit in &edits {
        drafts.edit(edit)?;
    }
    for file in &patches {
        drafts.patch(file)?;
    }
    within_limits(drafts.drafts.len(), text_bytes)?;
    let changes = drafts
        .drafts
        .into_iter()
        .map(Draft::finish)
        .collect::<Result<Vec<_>>>()?;
    separate(&changes)?;
    Ok(changes)
}

impl Drafts<'_> {
    /// The draft of an existing file, read once however many edits name it.
    fn existing(&mut self, raw_path: &str) -> Result<&mut Draft> {
        ensure!(
            !self
                .drafts
                .iter()
                .any(|draft| draft.change.absent() == Some(raw_path)),
            "{raw_path} is new in this change set; give its whole text where it is created, and name a moved file by its old path"
        );
        let (rel, _) = paths::existing(self.root, raw_path)?;
        let at = match self.drafts.iter().position(|d| d.change.path == rel) {
            Some(at) => at,
            None => {
                self.drafts.push(Draft {
                    change: Change::existing(self.root, &rel)?,
                    spans: Vec::new(),
                    edits: 0,
                });
                self.drafts.len() - 1
            }
        };
        let draft = &mut self.drafts[at];
        ensure!(
            draft.change.effect != Effect::Delete,
            "{rel} is deleted in this change set and cannot have other edits"
        );
        draft.edits += 1;
        Ok(draft)
    }

    fn create(&mut self, raw_path: &str, text: &str) -> Result<()> {
        let mut change = Change::created(self.root, raw_path)?;
        change.after = Some(text.to_string());
        self.drafts.push(Draft {
            spans: vec![Span {
                start: 0,
                end: 0,
                text: text.to_string(),
            }],
            change,
            edits: 1,
        });
        Ok(())
    }

    fn delete(&mut self, raw_path: &str) -> Result<&mut Draft> {
        let draft = self.existing(raw_path)?;
        let path = &draft.change.path;
        ensure!(
            draft.edits == 1,
            "{path} is deleted in this change set and cannot have other edits"
        );
        draft.change.text()?;
        draft.change.effect = Effect::Delete;
        draft.change.after = None;
        Ok(draft)
    }

    fn move_to(&mut self, raw_path: &str, to: &str) -> Result<&mut Draft> {
        let root = self.root;
        let draft = self.existing(raw_path)?;
        ensure!(
            draft.change.to.is_none(),
            "{} is moved twice in this change set",
            draft.change.path
        );
        draft.change.to = Some(paths::absent(root, to)?.0);
        draft.change.effect = Effect::Move;
        Ok(draft)
    }

    fn edit(&mut self, edit: &Edit) -> Result<()> {
        match edit {
            Edit::CreateFile { path, text } => return self.create(path, text),
            Edit::DeleteFile { path } => return self.delete(path).map(drop),
            Edit::MoveFile { path, to } => return self.move_to(path, to).map(drop),
            _ => {}
        }
        let draft = self.existing(edit.path())?;
        let rel = draft.change.path.clone();
        let source = draft.change.text()?;
        let snapshot = Snapshot::new(&rel, source);
        let span = match edit {
            Edit::Replace { old, new, .. } => {
                ensure!(old != new, "replacement is a no-op for {rel}");
                let at = snapshot.find(old, "old snippet")?;
                Span {
                    start: at.start,
                    end: at.end,
                    text: snapshot.adapt(new).into_owned(),
                }
            }
            Edit::Delete { old, .. } => {
                let at = snapshot.find(old, "old snippet")?;
                Span {
                    start: at.start,
                    end: at.end,
                    text: String::new(),
                }
            }
            Edit::InsertBefore { anchor, text, .. } => {
                let at = snapshot.find(anchor, "anchor")?.start;
                Span {
                    start: at,
                    end: at,
                    text: snapshot.adapt(text).into_owned(),
                }
            }
            Edit::InsertAfter { anchor, text, .. } => {
                let at = snapshot.find(anchor, "anchor")?.end;
                Span {
                    start: at,
                    end: at,
                    text: snapshot.adapt(text).into_owned(),
                }
            }
            Edit::Prepend { text, .. } => snapshot.prepend(text),
            Edit::Append { text, .. } => snapshot.append(text),
            Edit::ReplaceRange { range, text, .. } => snapshot.replace_lines(*range, text)?,
            Edit::DeleteRange { range, .. } => {
                let at = snapshot.lines(*range)?;
                Span {
                    start: at.start,
                    end: at.end,
                    text: String::new(),
                }
            }
            Edit::CreateFile { .. } | Edit::DeleteFile { .. } | Edit::MoveFile { .. } => {
                unreachable!("handled above")
            }
        };
        ensure!(
            span.start != span.end || !span.text.is_empty(),
            "an edit of {rel} changes nothing"
        );
        // One verbatim replacement keeps the prepared form earlier clients know.
        let block = match edit {
            Edit::Replace { old, new, .. }
                if span.text == *new && source.contains(old.as_str()) =>
            {
                Some((old.clone(), new.clone()))
            }
            _ => None,
        };
        draft.change.block = block;
        draft.spans.push(span);
        Ok(())
    }

    fn patch(&mut self, file: &FilePatch) -> Result<()> {
        let (old, new) = match (&file.old, &file.new) {
            (None, Some(new)) => return self.create(new, &file.created(new)?),
            (None, None) => unreachable!("the parser refuses a section without paths"),
            (Some(old), new) => (old, new),
        };
        let draft = match new {
            None => self.delete(old)?,
            Some(new) if new != old => self.move_to(old, new)?,
            Some(_) => self.existing(old)?,
        };
        let rel = draft.change.path.clone();
        let source = draft.change.before.clone().unwrap_or_default();
        let spans = file.spans(&rel, &Snapshot::new(&rel, &source), &source)?;
        if new.is_none() {
            let removed: usize = spans.iter().map(|span| span.end - span.start).sum();
            ensure!(
                removed == source.len() && spans.iter().all(|span| span.text.is_empty()),
                "the patch deletes {rel} but does not hold its whole current text"
            );
            return Ok(());
        }
        if !spans.is_empty() {
            draft.change.text()?;
        }
        draft.spans.extend(spans);
        Ok(())
    }
}

impl Draft {
    fn finish(self) -> Result<Change> {
        let Self {
            mut change,
            spans,
            edits,
        } = self;
        if change.effect == Effect::Delete {
            return Ok(change);
        }
        if edits != 1 || change.effect != Effect::Modify {
            change.block = None;
        }
        if !spans.is_empty() {
            change.set_spans(spans)?;
        }
        ensure!(
            change.effect != Effect::Modify || change.before != change.after,
            "the edits of {} change nothing",
            change.path
        );
        Ok(change)
    }
}
