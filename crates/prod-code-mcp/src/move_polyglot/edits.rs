/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Changes of a text by places, and the lines around a place.

use std::ops::Range;
use std::path::Path;

/// Changes of a text, at places of the text as it was.
#[derive(Default)]
pub(super) struct Edits(Vec<(Range<usize>, String)>);

impl Edits {
    pub fn replace(&mut self, range: Range<usize>, by: impl Into<String>) {
        self.0.push((range, by.into()));
    }

    pub fn cut(&mut self, range: Range<usize>) {
        self.replace(range, "");
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The same, with one of two blank lines gone when nothing is left between them.
    pub fn closed(self, text: &str) -> Self {
        let is_cut = |it: &(Range<usize>, String)| it.1.is_empty();
        let (mut cuts, mut all): (Vec<_>, Vec<_>) = self.0.into_iter().partition(is_cut);
        cuts.sort_by_key(|(it, _)| (it.start, it.end));
        let cuts = joined(cuts.into_iter().map(|(it, _)| it));
        let cuts = joined(cuts.iter().map(|it| hole(text, it)));
        all.extend(cuts.into_iter().map(|it| (it, String::new())));
        Self(all)
    }

    pub fn apply(self, text: &str) -> String {
        let mut out = text.to_string();
        let is_cut = |it: &(Range<usize>, String)| it.1.is_empty();
        let (mut cuts, mut all): (Vec<_>, Vec<_>) = self.0.into_iter().partition(is_cut);
        // Two statements that go can have the same blank lines around them.
        cuts.sort_by_key(|(it, _)| (it.start, it.end));
        let cuts = joined(cuts.into_iter().map(|(it, _)| it));
        all.extend(cuts.into_iter().map(|it| (it, String::new())));
        let mut edits = Self(all);
        edits.0.sort_by_key(|(range, _)| (range.start, range.end));
        for (range, by) in edits.0.into_iter().rev() {
            out.replace_range(range, &by);
        }
        out
    }
}

/// `ranges`, which are in their order, without two that touch each other.
fn joined(ranges: impl Iterator<Item = Range<usize>>) -> Vec<Range<usize>> {
    let mut found: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        match found.last_mut().filter(|last| range.start <= last.end) {
            Some(last) => last.end = last.end.max(range.end),
            None => found.push(range),
        }
    }
    found
}

/// The lines to cut for `lines`, with one of two blank ones around them.
fn hole(text: &str, lines: &Range<usize>) -> Range<usize> {
    let is_whole = line_start(text, lines.start) == lines.start
        && (lines.end == text.len() || line_start(text, lines.end) == lines.end);
    if !is_whole || lines.is_empty() {
        return lines.clone();
    }
    let above = text[..lines.start].trim_end_matches(['\n', '\r']).len();
    let breaks = text[above..lines.start].matches('\n').count();
    let is_blank = above == 0 || breaks > 1;
    let behind = &text[lines.end..];
    let blank = ["\r\n", "\n"].iter().find(|it| behind.starts_with(**it));
    match blank.filter(|_| is_blank) {
        Some(blank) => lines.start..lines.end + blank.len(),
        // Nothing comes below it.
        None if behind.is_empty() && breaks > 1 => above + newline(&text[above..]).len()..lines.end,
        None => lines.clone(),
    }
}

/// `now` without the blank lines at its top that `was` did not have.
pub(super) fn tidy(was: &str, now: String) -> String {
    match was.starts_with(['\r', '\n']) {
        true => now,
        false => now.trim_start_matches(['\r', '\n']).to_string(),
    }
}

pub(super) fn newline(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

pub(super) fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |at| at + 1)
}

/// The blanks in front of the code at `at`, when it is the first on its line.
pub(super) fn indent(text: &str, at: usize) -> &str {
    let blanks = &text[line_start(text, at)..at];
    if blanks.trim().is_empty() { blanks } else { "" }
}

/// The end of the line of `at`, in front of its line break.
pub(super) fn line_end(text: &str, at: usize) -> usize {
    let line = text[at..].split('\n').next().unwrap_or_default();
    at + line.trim_end_matches('\r').len()
}

/// The start of the line behind that of `at`.
pub(super) fn next_line(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |end| at + end + 1)
}

/// The mark in front of a text that some editors write.
const MARK: &str = "\u{feff}";

/// The text of `file` without a byte order mark.
pub(super) fn text_in(file: &Path) -> std::io::Result<String> {
    let text = std::fs::read_to_string(file)?;
    Ok(match text.strip_prefix(MARK) {
        Some(rest) => rest.to_string(),
        None => text,
    })
}

/// `text` for `file`, with the byte order mark that it has now.
pub(super) fn marked(file: &Path, text: String) -> String {
    let has_mark = std::fs::read(file).is_ok_and(|it| it.starts_with(MARK.as_bytes()));
    if has_mark {
        format!("{MARK}{text}")
    } else {
        text
    }
}
