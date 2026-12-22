/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Byte spans of one file's snapshot: where anchors and ranges are, and what replaces them.

use super::request::LineRange;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, ops::Range};

/// Bytes `start..end` of the file as it was read, and the text that takes their place.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in super::super) struct Span {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// A file's text as the preview read it. All edits of a change set are placed in it.
pub(super) struct Snapshot<'a> {
    rel: &'a str,
    source: &'a str,
    /// Every line ends in CRLF, so inserted text gets CRLF too.
    crlf: bool,
}

impl<'a> Snapshot<'a> {
    pub fn new(rel: &'a str, source: &'a str) -> Self {
        let mut newlines = source.match_indices('\n').peekable();
        let crlf = newlines.peek().is_some()
            && newlines.all(|(at, _)| at > 0 && source.as_bytes()[at - 1] == b'\r');
        Self { rel, source, crlf }
    }

    pub fn crlf(&self) -> bool {
        self.crlf
    }

    fn eol(&self) -> &'static str {
        if self.crlf { "\r\n" } else { "\n" }
    }

    /// `text` with the line endings of the file.
    pub fn adapt<'t>(&self, text: &'t str) -> Cow<'t, str> {
        if !self.crlf || !text.contains('\n') {
            return Cow::Borrowed(text);
        }
        Cow::Owned(text.replace("\r\n", "\n").replace('\n', "\r\n"))
    }

    fn line_of(&self, offset: usize) -> usize {
        self.source[..offset].matches('\n').count() + 1
    }

    /// Where `needle` is, which has to be in the file exactly once.
    pub fn find(&self, needle: &str, what: &str) -> Result<Range<usize>> {
        let rel = self.rel;
        ensure!(!needle.is_empty(), "{what} must not be empty for {rel}");
        let needle = if self.source.contains(needle) {
            Cow::Borrowed(needle)
        } else {
            self.adapt(needle)
        };
        let mut found = Vec::new();
        let mut from = 0;
        while let Some(at) = self.source[from..].find(&*needle) {
            found.push(from + at);
            if found.len() > 5 {
                break;
            }
            from += at + needle.chars().next().map_or(1, char::len_utf8);
        }
        match found[..] {
            [] => bail!("{what} not found in {rel}"),
            [at] => Ok(at..at + needle.len()),
            _ => {
                let lines: Vec<_> = found
                    .iter()
                    .take(5)
                    .map(|at| self.line_of(*at).to_string())
                    .collect();
                bail!(
                    "{what} occurs multiple times in {rel} (lines {}{}); include more of the text around it",
                    lines.join(", "),
                    if found.len() > 5 { ", ..." } else { "" }
                )
            }
        }
    }

    /// The bytes of a line range.
    pub fn lines(&self, range: LineRange) -> Result<Range<usize>> {
        let rel = self.rel;
        ensure!(
            range.start_line >= 1 && range.end_line >= range.start_line,
            "range of {rel} needs 1 <= start_line <= end_line"
        );
        let mut starts = vec![0];
        starts.extend(self.source.match_indices('\n').map(|(at, _)| at + 1));
        if starts.last() == Some(&self.source.len()) {
            starts.pop();
        }
        ensure!(
            range.end_line <= starts.len(),
            "range of {rel} ends at line {}, the file has {}",
            range.end_line,
            starts.len()
        );
        let line_end = |line: usize| starts.get(line).copied().unwrap_or(self.source.len());
        let column = |line: usize, character: usize| {
            self.column(starts[line - 1]..line_end(line), line, character)
        };
        let start = match range.start_character {
            Some(character) => column(range.start_line, character)?,
            None => starts[range.start_line - 1],
        };
        let end = match range.end_character {
            Some(character) => column(range.end_line, character)?,
            None => line_end(range.end_line),
        };
        ensure!(start <= end, "range of {rel} ends before it starts");
        Ok(start..end)
    }

    /// The byte at a 0-based LSP position, with a line or character past the end at the end.
    pub fn position(&self, line: usize, character: usize) -> usize {
        let start = match line {
            0 => 0,
            _ => self
                .source
                .match_indices('\n')
                .nth(line - 1)
                .map_or(self.source.len(), |(at, _)| at + 1),
        };
        let rest = &self.source[start..];
        let text = rest[..rest.find('\n').unwrap_or(rest.len())].trim_end_matches('\r');
        let mut units = 0;
        for (at, c) in text.char_indices() {
            if units >= character {
                return start + at;
            }
            units += c.len_utf16();
        }
        start + text.len()
    }

    /// The 1-based line and UTF-16 column of a byte.
    pub fn place_of(&self, offset: usize) -> (usize, usize) {
        let start = self.source[..offset].rfind('\n').map_or(0, |at| at + 1);
        (
            self.line_of(offset),
            self.source[start..offset].encode_utf16().count() + 1,
        )
    }

    fn column(&self, line: Range<usize>, number: usize, character: usize) -> Result<usize> {
        let rel = self.rel;
        ensure!(character >= 1, "characters of {rel} are counted from 1");
        let text = self.source[line.clone()].trim_end_matches(['\r', '\n']);
        let mut units = 1;
        for (at, c) in text.char_indices() {
            if units == character {
                return Ok(line.start + at);
            }
            units += c.len_utf16();
            ensure!(
                units <= character,
                "character {character} of {rel}:{number} is inside a character"
            );
        }
        ensure!(
            units == character,
            "{rel}:{number} has no character {character}"
        );
        Ok(line.start + text.len())
    }

    /// Text at the start of the file, on lines of its own.
    pub fn prepend(&self, text: &str) -> Span {
        let mut text = self.adapt(text).into_owned();
        if !text.ends_with('\n') && !self.source.is_empty() {
            text.push_str(self.eol());
        }
        // A byte order mark stays the first thing in the file.
        let start = if self.source.starts_with('\u{feff}') {
            3
        } else {
            0
        };
        Span {
            start,
            end: start,
            text,
        }
    }

    /// Text at the end of the file, on lines of its own. A file without a final newline still
    /// has none afterwards.
    pub fn append(&self, text: &str) -> Span {
        let end = self.source.len();
        let adapted = self.adapt(text);
        let text = if self.source.is_empty() {
            adapted.into_owned()
        } else if self.source.ends_with('\n') {
            let mut text = adapted.into_owned();
            if !text.ends_with('\n') {
                text.push_str(self.eol());
            }
            text
        } else {
            format!("{}{}", self.eol(), without_final_newline(&adapted))
        };
        Span {
            start: end,
            end,
            text,
        }
    }

    /// Whole lines replaced by `text`, which keeps the line structure around them.
    pub fn replace_lines(&self, range: LineRange, text: &str) -> Result<Span> {
        let at = self.lines(range)?;
        let mut text = self.adapt(text).into_owned();
        if range.end_character.is_none() && !text.is_empty() {
            if self.source[at.clone()].ends_with('\n') {
                if !text.ends_with('\n') {
                    text.push_str(self.eol());
                }
            } else {
                text.truncate(without_final_newline(&text).len());
            }
        }
        Ok(Span {
            start: at.start,
            end: at.end,
            text,
        })
    }
}

pub(super) fn without_final_newline(text: &str) -> &str {
    text.strip_suffix('\n')
        .map_or(text, |text| text.strip_suffix('\r').unwrap_or(text))
}

/// The spans in file order. Two that share a byte, or an insertion into text another edit
/// replaces, have no defined result and are refused. Insertions at one place keep the order of
/// the request.
pub(super) fn ordered(snapshot: &Snapshot, mut spans: Vec<Span>) -> Result<Vec<Span>> {
    spans.sort_by_key(|span| (span.start, span.end));
    for pair in spans.windows(2) {
        ensure!(
            pair[1].start >= pair[0].end,
            "edits overlap in {} at line {}; make them one edit",
            snapshot.rel,
            snapshot.line_of(pair[1].start)
        );
    }
    Ok(spans)
}

/// `source` with ordered spans replaced.
pub(super) fn splice(rel: &str, source: &str, spans: &[Span]) -> Result<String> {
    let mut out = String::with_capacity(source.len());
    let mut at = 0;
    for span in spans {
        ensure!(
            span.start >= at && span.end >= span.start,
            "edits of {rel} are out of order or overlap"
        );
        out.push_str(
            source
                .get(at..span.start)
                .with_context(|| format!("an edit of {rel} is outside its text"))?,
        );
        source
            .get(span.start..span.end)
            .with_context(|| format!("an edit of {rel} is outside its text"))?;
        out.push_str(&span.text);
        at = span.end;
    }
    out.push_str(&source[at..]);
    Ok(out)
}
