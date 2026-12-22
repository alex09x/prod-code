/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! One file of a change set: what it was, what it becomes, and how that is shown and written.

use super::spans::{Snapshot, Span, ordered, splice};
use super::{Effect, Summary, paths};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;

/// What a change set does to one file.
#[derive(Debug)]
pub(in super::super) struct Change {
    pub path: String,
    pub effect: Effect,
    pub to: Option<String>,
    /// The bytes read from disk; `None` for a file that is created.
    pub(super) base: Option<Vec<u8>>,
    /// The text before and after. A file that is not UTF-8 has neither and can only move.
    pub(super) before: Option<String>,
    pub(super) after: Option<String>,
    pub(super) spans: Vec<Span>,
    /// The single snippet replacement the change is, when it is no more than that.
    pub(super) block: Option<(String, String)>,
}

impl Change {
    /// The unchanged state of a file that exists.
    pub(super) fn existing(root: &Path, raw_path: &str) -> Result<Self> {
        let (path, absolute) = paths::existing(root, raw_path)?;
        let bytes = paths::read(&absolute, &path)?;
        let before = std::str::from_utf8(&bytes).ok().map(str::to_string);
        Ok(Self {
            path,
            effect: Effect::Modify,
            to: None,
            base: Some(bytes),
            after: before.clone(),
            before,
            spans: Vec::new(),
            block: None,
        })
    }

    /// An empty file where nothing is yet.
    pub(super) fn created(root: &Path, raw_path: &str) -> Result<Self> {
        Ok(Self {
            path: paths::absent(root, raw_path)?.0,
            effect: Effect::Create,
            to: None,
            base: None,
            before: Some(String::new()),
            after: Some(String::new()),
            spans: Vec::new(),
            block: None,
        })
    }

    pub(super) fn base_sha256(&self) -> Option<String> {
        self.base.as_deref().map(paths::sha256_hex)
    }

    pub(super) fn require(&self, expected: &str) -> Result<()> {
        let found = self.base_sha256().unwrap_or_default();
        ensure!(
            found == expected,
            "SHA-256 precondition mismatch for {}: expected {expected}, found {found}; the file changed since the preview, request a new one",
            self.path
        );
        Ok(())
    }

    pub(super) fn text(&self) -> Result<&str> {
        self.before
            .as_deref()
            .with_context(|| format!("{} is not valid UTF-8 text", self.path))
    }

    pub(super) fn replace_block(&mut self, old: &str, new: &str) -> Result<()> {
        ensure!(old != new, "replacement is a no-op for {}", self.path);
        let source = self.text()?;
        let snapshot = Snapshot::new(&self.path, source);
        let at = snapshot.find(old, "old snippet")?;
        let spans = vec![Span {
            start: at.start,
            end: at.end,
            text: snapshot.adapt(new).into_owned(),
        }];
        self.set_spans(spans)
    }

    pub(super) fn set_spans(&mut self, spans: Vec<Span>) -> Result<()> {
        let source = self.text()?;
        let spans = ordered(&Snapshot::new(&self.path, source), spans)?;
        self.after = Some(splice(&self.path, source, &spans)?);
        self.spans = spans;
        Ok(())
    }

    /// The path the change needs free.
    pub(super) fn absent(&self) -> Option<&str> {
        match self.effect {
            Effect::Create => Some(&self.path),
            Effect::Move => self.to.as_deref(),
            Effect::Modify | Effect::Delete => None,
        }
    }

    /// The two texts the diff compares. The second is empty for a deleted file.
    fn sides(&self) -> (&str, &str) {
        (
            self.before.as_deref().unwrap_or_default(),
            self.after.as_deref().unwrap_or_default(),
        )
    }

    pub(in super::super) fn summary(&self) -> Summary {
        let (before, after) = self.sides();
        let (mut added, mut removed) = (0, 0);
        for change in similar::TextDiff::from_lines(before, after).iter_all_changes() {
            match change.tag() {
                similar::ChangeTag::Insert => added += 1,
                similar::ChangeTag::Delete => removed += 1,
                similar::ChangeTag::Equal => {}
            }
        }
        Summary {
            path: self.path.clone(),
            effect: self.effect,
            to: self.to.clone(),
            added,
            removed,
        }
    }

    pub(super) fn diff(&self) -> String {
        let path = &self.path;
        let to = self.to.as_ref().unwrap_or(path);
        let (old_header, new_header) = match self.effect {
            Effect::Create => ("/dev/null".into(), format!("b/{path}")),
            Effect::Delete => (format!("a/{path}"), "/dev/null".into()),
            Effect::Modify | Effect::Move => (format!("a/{path}"), format!("b/{to}")),
        };
        let mut out = match self.effect {
            Effect::Modify => String::new(),
            Effect::Create => format!("diff --git a/{path} b/{path}\nnew file mode 100644\n"),
            Effect::Delete => format!("diff --git a/{path} b/{path}\ndeleted file mode 100644\n"),
            Effect::Move => {
                format!("diff --git a/{path} b/{to}\nrename from {path}\nrename to {to}\n")
            }
        };
        let (before, after) = self.sides();
        out.push_str(
            &similar::TextDiff::from_lines(before, after)
                .unified_diff()
                .context_radius(3)
                .header(&old_header, &new_header)
                .to_string(),
        );
        out
    }

    /// The change as resource operations and one whole-text edit of a `WorkspaceEdit`.
    pub(super) fn operations(&self, root: &Path) -> Vec<Value> {
        let uri = |rel: &str| prod_code_protocol::path::file_uri(&root.join(rel));
        let text = |rel: &str| {
            let end = end_position(self.before.as_deref().unwrap_or_default());
            json!({
                "textDocument": { "uri": uri(rel), "version": null },
                "edits": [{
                    "range": {
                        "start": { "line": 0, "character": 0 },
                        "end": { "line": end.0, "character": end.1 },
                    },
                    "newText": self.after,
                }],
            })
        };
        match self.effect {
            Effect::Modify => vec![text(&self.path)],
            Effect::Create => vec![
                json!({"kind": "create", "uri": uri(&self.path)}),
                text(&self.path),
            ],
            Effect::Delete => vec![json!({"kind": "delete", "uri": uri(&self.path)})],
            Effect::Move => {
                let to = self.to.as_deref().unwrap_or(&self.path);
                let mut steps =
                    vec![json!({"kind": "rename", "oldUri": uri(&self.path), "newUri": uri(to)})];
                if !self.spans.is_empty() {
                    steps.push(text(to));
                }
                steps
            }
        }
    }

    /// What is on disk now, compared with the two states the change knows.
    pub(super) fn state(&self, root: &Path) -> &'static str {
        let holds = |rel: &str, bytes: Option<&[u8]>| {
            let path = root.join(rel);
            match bytes {
                Some(bytes) => std::fs::read(path).is_ok_and(|found| found == bytes),
                None => std::fs::symlink_metadata(path).is_err(),
            }
        };
        let after = self
            .after
            .as_ref()
            .map(|text| text.as_bytes())
            .or(self.base.as_deref());
        let (before, done) = match (self.effect, &self.to) {
            (Effect::Move, Some(to)) => (
                holds(&self.path, self.base.as_deref()) && holds(to, None),
                holds(&self.path, None) && holds(to, after),
            ),
            (Effect::Delete, _) => (
                holds(&self.path, self.base.as_deref()),
                holds(&self.path, None),
            ),
            _ => (
                holds(&self.path, self.base.as_deref()),
                holds(&self.path, after),
            ),
        };
        match (before, done) {
            (true, _) => "unchanged",
            (false, true) => "written",
            (false, false) => "unknown",
        }
    }
}

/// The end of `text` as an LSP position.
pub(super) fn end_position(text: &str) -> (u64, u64) {
    match text.rsplit_once('\n') {
        Some((before, tail)) => (
            before.bytes().filter(|&b| b == b'\n').count() as u64 + 1,
            tail.encode_utf16().count() as u64,
        ),
        None => (0, text.encode_utf16().count() as u64),
    }
}
