/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Tells a file's old errors from new ones when an edit adds or removes code (#2390).
//!
//! An error is the file's own when the same code gave the same message in the same block, for
//! example the same function of the same class. A line that moved to another function is new
//! there. Rust has a stricter check of its own in `scope`.

mod braces;
mod indent;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::hash::Hash;
use std::path::Path;

use crate::diagnostics::filter::unchecked;
use crate::diagnostics::types::DocDiagnostic;
use crate::lang::language_id_for_path;

/// Errors about a module or a header that is not installed. The error marks its name, so the same
/// name on a changed import line has the same cause.
const MISSING_MODULE: &[&str] = &[
    "2307",
    "2792",
    "7016",
    "reportMissingImports",
    "reportMissingModuleSource",
    "reportMissingTypeStubs",
    "BrokenImport",
    "pp_file_not_found",
];

/// Words of a header that do not name the block it opens.
const UNNAMED: &str = "abstract async class const constexpr declare def default enum export \
     extension extern final fun func function inline interface internal let module mutating \
     namespace object open override private protected protocol public readonly sealed static \
     struct template type typedef unsafe val var virtual";

fn names(word: &str) -> bool {
    !UNNAMED.split(' ').any(|unnamed| unnamed == word)
}

/// What a statement has said so far, to name the block it opens.
#[derive(Default)]
struct Header {
    first: Option<String>,
    called: Option<String>,
    last: Option<String>,
}

impl Header {
    fn word(&mut self, word: &str) {
        if self.first.is_none() && names(word) {
            self.first = Some(word.to_string());
        }
        self.last = Some(word.to_string());
    }

    /// An opening parenthesis right after the last word: a function's name, or a call's.
    fn call(&mut self) {
        if let Some(last) = self.last.as_ref().filter(|word| names(word)) {
            self.called = Some(last.clone());
        }
    }

    /// `class A` and `class A(B)` have the same name.
    fn label(&self) -> String {
        let first = self.first.as_deref().unwrap_or_default();
        match self.called.as_deref().filter(|called| *called != first) {
            Some(called) => format!("{first}:{called}"),
            None => first.to_string(),
        }
    }
}

/// For each line, the names of the blocks it starts in, outermost first.
struct Blocks(Vec<String>);

impl Blocks {
    /// `None` for a language this cannot read, and for text whose brackets do not match.
    fn new(text: &str, file: &str) -> Option<Self> {
        match language_id_for_path(Path::new(file)) {
            "python" => indent::paths(text),
            language @ ("typescript" | "typescriptreact" | "javascript" | "javascriptreact"
            | "go" | "c" | "cpp" | "java" | "kotlin" | "csharp" | "swift") => {
                braces::paths(text, language)
            }
            _ => None,
        }
        .map(Self)
    }

    fn at(&self, line: u32) -> Option<&str> {
        Some(self.0.get(line.checked_sub(1)? as usize)?.as_str())
    }
}

/// One side of an edit: a text and its diagnostics, with those already paired marked in `paired`.
pub(super) struct Side<'a> {
    pub text: &'a str,
    pub items: &'a [DocDiagnostic],
    pub paired: &'a mut [bool],
}

/// Pairs the diagnostics of `after` with those of `before` that are the same error. One before
/// the edit accounts for at most one after it, so a second copy is the edit's.
pub(super) fn pair_same_errors(file: &str, before: Side<'_>, after: Side<'_>) {
    let old_lines: Vec<_> = before.text.lines().collect();
    let new_lines: Vec<_> = after.text.lines().collect();
    if let (Some(old), Some(new)) = (
        Blocks::new(before.text, file),
        Blocks::new(after.text, file),
    ) {
        pair(
            before.items.iter().map(|d| occurrence(d, &old_lines, &old)),
            before.paired,
            after.items.iter().map(|d| occurrence(d, &new_lines, &new)),
            after.paired,
        );
    }
    pair(
        before.items.iter().map(|d| missing_module(d, &old_lines)),
        before.paired,
        after.items.iter().map(|d| missing_module(d, &new_lines)),
        after.paired,
    );
}

/// Marks each unpaired old and new diagnostic with equal keys as a pair.
fn pair<K: Hash + Eq>(
    old: impl Iterator<Item = Option<K>>,
    old_paired: &mut [bool],
    new: impl Iterator<Item = Option<K>>,
    new_paired: &mut [bool],
) {
    let mut known: HashMap<K, Vec<&mut bool>> = HashMap::new();
    for (key, paired) in old.zip(old_paired) {
        if let Some(key) = key.filter(|_| !*paired) {
            known.entry(key).or_default().push(paired);
        }
    }
    for (key, paired) in new.zip(new_paired) {
        if let Some(from) = key
            .filter(|_| !*paired)
            .and_then(|key| known.get_mut(&key)?.pop())
        {
            *from = true;
            *paired = true;
        }
    }
}

/// What a missing module's error says, and the name it marks.
fn missing_module<'a>(
    d: &'a DocDiagnostic,
    lines: &[&str],
) -> Option<(&'a str, &'a str, &'a str, Vec<u16>)> {
    let code = d.code.as_deref().filter(|c| MISSING_MODULE.contains(c))?;
    let (_, end) = d.end.filter(|(line, _)| *line == d.line)?;
    let line = lines.get(d.line.checked_sub(1)? as usize)?.encode_utf16();
    let name = line
        .skip(d.col.checked_sub(1)? as usize)
        .take(end.checked_sub(d.col)? as usize);
    Some((code, &d.severity, &d.message, name.collect()))
}

/// What makes a diagnostic the same one after an edit: what it says, the lines it marks, where on
/// them, and the block they are in.
#[derive(PartialEq, Eq, Hash)]
struct Occurrence<'a> {
    severity: &'a str,
    code: Option<&'a str>,
    message: &'a str,
    source: Option<&'a str>,
    lines: &'a [&'a str],
    col: u32,
    end_col: Option<u32>,
    block: &'a str,
}

fn occurrence<'a>(
    d: &'a DocDiagnostic,
    lines: &'a [&'a str],
    blocks: &'a Blocks,
) -> Option<Occurrence<'a>> {
    if unchecked(d) {
        return None;
    }
    let first = d.line.checked_sub(1)? as usize;
    let last = d.end.map_or(d.line, |(line, _)| line) as usize;
    Some(Occurrence {
        severity: &d.severity,
        code: d.code.as_deref(),
        message: &d.message,
        source: d.source.as_deref(),
        lines: lines.get(first..last)?,
        col: d.col,
        end_col: d.end.map(|(_, col)| col),
        block: blocks.at(d.line)?,
    })
}
