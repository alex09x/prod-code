/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a preview step asks for: a list of edits, a unified diff, or both.

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::Value;

/// The arguments of a preview step.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct Request {
    #[serde(default)]
    pub edits: Vec<Value>,
    #[serde(default)]
    pub patch: Option<String>,
    /// Also ask the analyzers about the whole proposal, in memory.
    #[serde(default)]
    pub validate: bool,
}

/// One edit. Every anchor and range is of the file as the preview reads it, whatever the other
/// edits of the same preview do. An edit without `op` replaces `old` with `new`.
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Edit {
    Replace {
        path: String,
        old: String,
        new: String,
    },
    Delete {
        path: String,
        old: String,
    },
    InsertBefore {
        path: String,
        anchor: String,
        text: String,
    },
    InsertAfter {
        path: String,
        anchor: String,
        text: String,
    },
    Prepend {
        path: String,
        text: String,
    },
    Append {
        path: String,
        text: String,
    },
    ReplaceRange {
        path: String,
        range: LineRange,
        text: String,
    },
    DeleteRange {
        path: String,
        range: LineRange,
    },
    CreateFile {
        path: String,
        text: String,
    },
    DeleteFile {
        path: String,
    },
    #[serde(alias = "rename_file")]
    MoveFile {
        path: String,
        to: String,
    },
}

/// Lines `start_line..=end_line`, 1-based. Without characters the range is whole lines. With
/// them it starts at `start_character` and ends before `end_character`, 1-based UTF-16 columns.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LineRange {
    pub start_line: usize,
    pub end_line: usize,
    #[serde(default)]
    pub start_character: Option<usize>,
    #[serde(default)]
    pub end_character: Option<usize>,
}

impl Edit {
    pub fn parse(value: &Value, index: usize) -> Result<Self> {
        let Some(object) = value.as_object() else {
            bail!("edits[{index}] must be an object");
        };
        let mut object = object.clone();
        object
            .entry("op")
            .or_insert_with(|| Value::String("replace".into()));
        serde_json::from_value(Value::Object(object)).with_context(|| format!("edits[{index}]"))
    }

    pub fn path(&self) -> &str {
        match self {
            Self::Replace { path, .. }
            | Self::Delete { path, .. }
            | Self::InsertBefore { path, .. }
            | Self::InsertAfter { path, .. }
            | Self::Prepend { path, .. }
            | Self::Append { path, .. }
            | Self::ReplaceRange { path, .. }
            | Self::DeleteRange { path, .. }
            | Self::CreateFile { path, .. }
            | Self::DeleteFile { path }
            | Self::MoveFile { path, .. } => path,
        }
    }

    /// The bytes of text the edit carries, for the size limit of a request.
    pub fn text_bytes(&self) -> usize {
        match self {
            Self::Replace { old, new, .. } => old.len() + new.len(),
            Self::Delete { old, .. } => old.len(),
            Self::InsertBefore { anchor, text, .. } | Self::InsertAfter { anchor, text, .. } => {
                anchor.len() + text.len()
            }
            Self::Prepend { text, .. }
            | Self::Append { text, .. }
            | Self::ReplaceRange { text, .. }
            | Self::CreateFile { text, .. } => text.len(),
            Self::DeleteRange { .. } | Self::DeleteFile { .. } | Self::MoveFile { .. } => 0,
        }
    }
}
