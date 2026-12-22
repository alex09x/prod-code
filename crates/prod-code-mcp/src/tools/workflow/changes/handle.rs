/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Handles: a piece of a file as one call read it, named in a later one.
//!
//! A handle is text that holds everything it refers to, so it outlives the call and the server:
//! `src/lib.rs#3-9@6f1c0a9be2d4.51c07be2`. That is the path, the lines (or `3:5-9:2`, columns
//! counted from 1 in UTF-16 with an exclusive end), the start of the file's SHA-256 and the
//! start of the checkout's. It is honored only in that checkout and for that content.

use super::request::LineRange;
use super::{Change, paths};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::path::Path;

const REVISION: usize = 12;
const CHECKOUT: usize = 8;

#[derive(Debug)]
pub(in super::super) struct Handle {
    pub path: String,
    pub(super) range: LineRange,
    revision: String,
    checkout: String,
}

/// An edit of what a handle names.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HandleEdit {
    pub op: HandleOp,
    pub handle: String,
    #[serde(default, alias = "new")]
    pub text: String,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum HandleOp {
    Replace,
    Delete,
    InsertBefore,
    InsertAfter,
}

fn checkout_id(canonical_root: &Path) -> String {
    let mut id = paths::sha256_hex(canonical_root.to_string_lossy().as_bytes());
    id.truncate(CHECKOUT);
    id
}

impl Handle {
    pub(super) fn new(canonical_root: &Path, path: &str, bytes: &[u8], range: LineRange) -> Self {
        let mut revision = paths::sha256_hex(bytes);
        revision.truncate(REVISION);
        Self {
            path: path.to_string(),
            range,
            revision,
            checkout: checkout_id(canonical_root),
        }
    }

    pub fn parse(text: &str) -> Result<Self> {
        let malformed = || format!("not a handle: {text}");
        let (rest, state) = text.rsplit_once('@').with_context(malformed)?;
        let (path, range) = rest.rsplit_once('#').with_context(malformed)?;
        let (revision, checkout) = state.split_once('.').with_context(malformed)?;
        let (start, end) = range.split_once('-').with_context(malformed)?;
        let place = |text: &str| -> Result<(usize, Option<usize>)> {
            Ok(match text.split_once(':') {
                Some((line, character)) => (line.parse()?, Some(character.parse()?)),
                None => (text.parse()?, None),
            })
        };
        let (start_line, start_character) = place(start).with_context(malformed)?;
        let (end_line, end_character) = place(end).with_context(malformed)?;
        ensure!(
            !path.is_empty()
                && revision.len() == REVISION
                && checkout.len() == CHECKOUT
                && start_character.is_some() == end_character.is_some(),
            malformed()
        );
        Ok(Self {
            path: path.to_string(),
            range: LineRange {
                start_line,
                end_line,
                start_character,
                end_character,
            },
            revision: revision.to_string(),
            checkout: checkout.to_string(),
        })
    }

    /// The file the handle was made for, if it is still that file.
    pub(super) fn open(&self, canonical_root: &Path) -> Result<Change> {
        ensure!(
            self.checkout == checkout_id(canonical_root),
            "the handle of {} belongs to another checkout; read the file in this one",
            self.path
        );
        let file = Change::existing(canonical_root, &self.path)
            .with_context(|| format!("the handle of {} is stale; read it again", self.path))?;
        ensure!(
            file.base_sha256()
                .is_some_and(|sha| sha.starts_with(&self.revision)),
            "the handle is stale: {} changed since it was read; read it again",
            self.path
        );
        Ok(file)
    }
}

impl std::fmt::Display for Handle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let place = |line: usize, character: Option<usize>| match character {
            Some(character) => format!("{line}:{character}"),
            None => line.to_string(),
        };
        write!(
            f,
            "{}#{}-{}@{}.{}",
            self.path,
            place(self.range.start_line, self.range.start_character),
            place(self.range.end_line, self.range.end_character),
            self.revision,
            self.checkout
        )
    }
}
