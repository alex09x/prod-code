/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The prepared change a preview returns and an apply takes back: each file with the content and
//! existence it was planned against.

use super::spans::{Span, splice};
use super::{Change, Effect, paths};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

/// One unique snippet replaced in an existing file: the first form of a prepared file, which a
/// preview still returns when a file has one plain replacement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct Block {
    pub path: String,
    pub base_sha256: String,
    pub old: String,
    pub new: String,
}

/// Any other change of a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct FileChange {
    pub path: String,
    pub effect: Effect,
    /// The bytes the file has to have still. Not there for a file that is created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_sha256: Option<String>,
    /// Where the file moves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// The path that has to be free still: a created file's, or `to`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub absent: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) spans: Vec<Span>,
    /// The bytes the change leaves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, try_from = "Value")]
pub(in super::super) enum PreparedFile {
    Block(Block),
    Change(FileChange),
}

impl TryFrom<Value> for PreparedFile {
    type Error = serde_json::Error;

    /// By its fields, so that a malformed entry says what is wrong with it.
    fn try_from(value: Value) -> Result<Self, Self::Error> {
        if value.get("effect").is_some() {
            serde_json::from_value(value).map(Self::Change)
        } else {
            serde_json::from_value(value).map(Self::Block)
        }
    }
}

impl PreparedFile {
    /// What a planned change needs to be applied later.
    pub(super) fn of(change: &Change) -> Self {
        if let Some((old, new)) = &change.block {
            return Self::Block(Block {
                path: change.path.clone(),
                base_sha256: change.base_sha256().unwrap_or_default(),
                old: old.clone(),
                new: new.clone(),
            });
        }
        Self::Change(FileChange {
            path: change.path.clone(),
            effect: change.effect,
            base_sha256: change.base_sha256(),
            to: change.to.clone(),
            absent: change.absent().map(str::to_string),
            spans: change.spans.clone(),
            result_sha256: change
                .after
                .as_ref()
                .map(|text| paths::sha256_hex(text.as_bytes())),
        })
    }

    pub(super) fn text_bytes(&self) -> usize {
        match self {
            Self::Block(block) => block.old.len() + block.new.len(),
            Self::Change(change) => change.spans.iter().map(|span| span.text.len()).sum(),
        }
    }

    /// The change against the checkout as it is now, or why it no longer applies.
    pub(super) fn recheck(&self, root: &Path) -> Result<Change> {
        match self {
            Self::Block(block) => {
                let mut change = Change::existing(root, &block.path)?;
                change.require(&block.base_sha256)?;
                change.replace_block(&block.old, &block.new)?;
                Ok(change)
            }
            Self::Change(prepared) => prepared.recheck(root),
        }
    }
}

impl FileChange {
    fn recheck(&self, root: &Path) -> Result<Change> {
        let path = &self.path;
        let mut change = if self.effect == Effect::Create {
            ensure!(
                self.base_sha256.is_none() && self.to.is_none(),
                "a created file has no base and no destination: {path}"
            );
            Change::created(root, path)?
        } else {
            let mut change = Change::existing(root, path)?;
            change.require(
                self.base_sha256
                    .as_deref()
                    .with_context(|| format!("prepared change of {path} has no base_sha256"))?,
            )?;
            change.effect = self.effect;
            change
        };
        ensure!(
            (self.effect == Effect::Move) == self.to.is_some(),
            "only a moved file has a destination: {path}"
        );
        if let Some(to) = &self.to {
            change.to = Some(paths::absent(root, to)?.0);
        }
        ensure!(
            self.absent.as_deref() == change.absent(),
            "prepared change of {path} does not name the path it needs free"
        );
        if self.effect == Effect::Delete {
            ensure!(self.spans.is_empty(), "a deleted file has no edits: {path}");
            change.after = None;
            return Ok(change);
        }
        if let Some(before) = &change.before {
            change.after = Some(splice(path, before, &self.spans)?);
        } else {
            ensure!(self.spans.is_empty(), "{path} is not valid UTF-8 text");
        }
        change.spans = self.spans.clone();
        ensure!(
            self.result_sha256
                == change
                    .after
                    .as_ref()
                    .map(|text| paths::sha256_hex(text.as_bytes())),
            "prepared change of {path} does not give the result it was previewed with"
        );
        Ok(change)
    }
}
