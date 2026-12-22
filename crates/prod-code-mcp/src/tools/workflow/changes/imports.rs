/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Adding and removing import statements at the top level of a file.

use super::code::Code;
use super::decl::docstring;
use super::import_list::without_name;
use super::placing::span;
use super::spans::Span;
use crate::parameter_object::Language;
use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use std::ops::Range;

/// `add_import` and `remove_import`. `import` is the statement as the file has it. With `name`
/// only that name leaves the statement's list.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ImportEdit {
    pub op: ImportOp,
    pub path: String,
    pub import: String,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum ImportOp {
    AddImport,
    RemoveImport,
}

/// An import of the file: a statement, or one line of a Go `import ( ... )` group.
#[derive(Debug)]
struct Import {
    range: Range<usize>,
    grouped: bool,
}

/// The imports at the top level, and where the first one would go in a file without any.
struct Imports {
    found: Vec<Import>,
    first_at: usize,
}

impl ImportEdit {
    pub fn spans(&self, code: &Code) -> Result<Vec<Span>> {
        let wanted = self.import.trim();
        ensure!(!wanted.is_empty(), "`import` is empty");
        let imports = Imports::of(code);
        let known: Vec<_> = imports
            .found
            .iter()
            .filter(|found| {
                normal(code.language, &code.text[found.range.clone()])
                    == normal(code.language, wanted)
            })
            .collect();
        match self.op {
            ImportOp::AddImport => {
                ensure!(self.name.is_none(), "`name` is for remove_import");
                ensure!(
                    known.is_empty(),
                    "{} imports it already: {wanted}",
                    self.path
                );
                ensure!(
                    code.language == Language::Go || is_import(code.language, wanted),
                    "`import` has to be a whole {} import statement: {wanted}",
                    code.language.label()
                );
                Ok(vec![imports.addition(code, wanted)])
            }
            ImportOp::RemoveImport => {
                let [import] = known[..] else {
                    bail!(
                        "{} has {} top-level import(s) `{wanted}`",
                        self.path,
                        known.len()
                    );
                };
                if let Some(name) = &self.name
                    && let Some(kept) = without_name(code, &import.range, name)?
                {
                    return Ok(vec![kept]);
                }
                let start = code.line_start(import.range.start);
                ensure!(
                    start == 0
                        || !code
                            .line(code.line_start(start - 1))
                            .trim()
                            .starts_with("#["),
                    "the import has an attribute above it; remove both with a text edit"
                );
                Ok(vec![span(start, code.next_line(import.range.end), "")])
            }
        }
    }
}

impl Imports {
    fn of(code: &Code) -> Self {
        let mut found = Vec::new();
        let mut first_at = 0;
        let mut at = 0;
        while at < code.text.len() {
            let Some(first) = code.first_code(at, code.text.len()) else {
                break;
            };
            let line = code.line_start(first);
            let text = &code.text[first..];
            if code.language == Language::Rust && text.starts_with("#[") {
                let Some(close) = code.close_of(first + 1) else {
                    break;
                };
                at = close + 1;
                continue;
            }
            let end = code.statement_end(first);
            if first == line && is_import(code.language, text) {
                let open = (code.language == Language::Go)
                    .then(|| code.first_code(first + "import".len(), end))
                    .flatten()
                    .filter(|open| code.code(*open) == Some(b'('));
                match open {
                    Some(open) => found.extend(group(code, open)),
                    None => found.push(Import {
                        range: first..end,
                        grouped: false,
                    }),
                }
            } else if !stands_above_imports(code.language, text)
                && !is_directive(code.language, code.line(line))
            {
                if found.is_empty() {
                    first_at = first_at.max(above(code, line, first_at));
                }
                return Self { found, first_at };
            }
            at = code.next_line(end);
            if found.is_empty() {
                first_at = at;
            }
        }
        if found.is_empty() {
            first_at = first_at.max(above(code, code.text.len(), first_at));
        }
        Self { found, first_at }
    }

    fn addition(&self, code: &Code, wanted: &str) -> Span {
        if let Some(last) = self.found.last() {
            let at = code.line_end(last.range.end);
            let at = at - usize::from(code.text[..at].ends_with('\r'));
            let line = match code.language {
                Language::Go if last.grouped => format!("\t{}", go_spec(wanted)),
                Language::Go => format!("import {}", go_spec(wanted)),
                _ => wanted.to_string(),
            };
            return span(at, at, &format!("\n{line}"));
        }
        let line = if code.language == Language::Go {
            format!("import {}", go_spec(wanted))
        } else {
            wanted.to_string()
        };
        let at = self.first_at;
        let above = if at > 0 && !code.text[..at].ends_with("\n\n") && !blank_above(code, at) {
            "\n"
        } else {
            ""
        };
        let below = if at < code.text.len() && !code.line(at).trim().is_empty() {
            "\n"
        } else {
            ""
        };
        span(at, at, &format!("{above}{line}\n{below}"))
    }
}

fn blank_above(code: &Code, at: usize) -> bool {
    code.line(code.line_start(at - 1)).trim().is_empty()
}

/// Past the comments, the docstring and the blank line that stand between `from` and the first
/// declaration at `line`, but not past what documents that declaration.
fn above(code: &Code, line: usize, from: usize) -> usize {
    let mut at = from;
    let mut start = from;
    while start < line {
        let next = code.next_line(start);
        let content = code.line(start).trim();
        if content.is_empty()
            || content.starts_with("//!")
            || content.starts_with("#!")
            || is_directive(code.language, content)
        {
            at = next;
        }
        if code.language == Language::Python
            && let Some(doc) = docstring(code, start, line)
        {
            at = code.next_line(doc.end);
            start = at;
            continue;
        }
        start = next;
    }
    at
}

/// `"use strict"` and its like, which have to stay above the imports.
fn is_directive(language: Language, line: &str) -> bool {
    matches!(language, Language::TypeScript | Language::JavaScript) && line.starts_with(['"', '\''])
}

fn group(code: &Code, open: usize) -> Vec<Import> {
    let close = code.close_of(open).unwrap_or(code.text.len());
    let mut lines = Vec::new();
    let mut at = code.next_line(open);
    while at < close {
        let line = code.line(at);
        let spec = line.split("//").next().unwrap_or(line);
        if spec.contains(['"', '`']) {
            let start = at + line.len() - line.trim_start().len();
            lines.push(Import {
                range: start..at + spec.trim_end().len(),
                grouped: true,
            });
        }
        at = code.next_line(at);
    }
    lines
}

fn word_after<'t>(text: &'t str, word: &str) -> Option<&'t str> {
    text.strip_prefix(word)
        .filter(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
}

fn is_import(language: Language, text: &str) -> bool {
    match language {
        Language::Rust => {
            let mut rest = text;
            if let Some(after) = word_after(text, "pub") {
                rest = after.trim_start();
                if rest.starts_with('(') {
                    rest = rest
                        .split_once(')')
                        .map_or("", |(_, rest)| rest)
                        .trim_start();
                }
            }
            word_after(rest, "use").is_some()
        }
        Language::Python => {
            word_after(text, "import").is_some() || word_after(text, "from").is_some()
        }
        Language::C | Language::Cpp => text
            .strip_prefix('#')
            .is_some_and(|rest| rest.trim_start().starts_with("include")),
        Language::Swift => {
            word_after(text, "import").is_some()
                || text.starts_with('@')
                    && text
                        .lines()
                        .next()
                        .is_some_and(|line| line.contains(" import "))
        }
        // `import(...)` loads at run time.
        Language::TypeScript | Language::JavaScript => word_after(text, "import")
            .is_some_and(|rest| !rest.trim_start().starts_with(['(', '.'])),
        Language::Go | Language::Java => word_after(text, "import").is_some(),
    }
}

/// Statements an import follows: a package clause, a module attribute, a `mod name;`.
fn stands_above_imports(language: Language, text: &str) -> bool {
    match language {
        Language::Rust => {
            text.starts_with("#![")
                || text.starts_with("extern crate ")
                || ["mod ", "pub mod "].iter().any(|start| {
                    text.starts_with(start)
                        && text
                            .find([';', '{'])
                            .is_some_and(|at| text.as_bytes()[at] == b';')
                })
        }
        Language::Go | Language::Java => word_after(text, "package").is_some(),
        Language::C | Language::Cpp => ["#pragma once", "#ifndef", "#define"]
            .iter()
            .any(|start| text.starts_with(start)),
        _ => false,
    }
}

/// The path of a Go import, given as the statement, as `"path"` or as `path`.
fn go_spec(wanted: &str) -> String {
    let spec = word_after(wanted, "import").unwrap_or(wanted).trim();
    if spec.contains(['"', '`']) {
        spec.to_string()
    } else {
        format!("\"{spec}\"")
    }
}

/// The statement without what may be written either way.
fn normal(language: Language, statement: &str) -> String {
    let statement = statement.trim();
    let statement = if language == Language::Go {
        go_spec(statement)
    } else {
        statement.trim_end_matches(';').to_string()
    };
    statement
        .replace('\'', "\"")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
