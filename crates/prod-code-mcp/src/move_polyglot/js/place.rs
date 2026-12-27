/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Adding an import to a text, and taking a name out of one.

use std::ops::Range;
use std::path::Path;

use oxc_ast::ast::{Program, Statement};
use oxc_span::GetSpan;

use super::clause::{Clause, Entry, clauses, local_name};
use super::item::starts_at;
use super::read::{range, read};
use crate::move_polyglot::edits::{Edits, indent, line_end, line_start, newline, next_line};
use crate::move_polyglot::entries::{beside, cuts};
use crate::move_polyglot::specifiers::without_extension;

/// Where `sign` is in `text` from `at` on, outside of comments.
pub(super) fn sign_at(text: &str, mut at: usize, sign: char) -> Option<usize> {
    loop {
        let rest = &text[at..];
        at += if rest.starts_with("//") {
            rest.find('\n')?
        } else if rest.starts_with("/*") {
            rest.find("*/")? + 2
        } else {
            let next = rest.chars().next()?;
            if next == sign {
                return Some(at);
            }
            next.len_utf8()
        };
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(in crate::move_polyglot) enum Kind {
    /// `{ take }`
    Named,
    /// `take`
    Default,
    /// `* as a`
    Whole,
}

/// An import that a text needs.
pub(in crate::move_polyglot) struct Wanted<'a> {
    pub kind: Kind,
    /// `take`, `take as pull`, `type take`, or `* as a`.
    pub entry: &'a str,
    pub module: &'a str,
    /// It is an `import type`.
    pub is_type: bool,
    /// `with { type: "json" }`, or nothing.
    pub attributes: &'a str,
    /// The comment that belongs above it: `// @ts-ignore`.
    pub above: &'a str,
}

impl Wanted<'_> {
    pub fn statement(&self, quote: &str, end: &str) -> String {
        let kind = if self.is_type { "type " } else { "" };
        let names = match self.kind {
            Kind::Named => format!("{{ {} }}", self.entry),
            _ => self.entry.to_string(),
        };
        let with = match self.attributes {
            "" => String::new(),
            attributes => format!(" {attributes}"),
        };
        format!(
            "import {kind}{names} from {quote}{}{quote}{with}{end}",
            self.module
        )
    }
}

/// `text` of `file` with the `wanted` import, in the braces of one from the same module or on a line
/// of its own behind the others.
pub(in crate::move_polyglot) fn with_import(text: &str, file: &Path, wanted: &Wanted) -> String {
    let added = read(text, file, |source| {
        let clauses = clauses(source.program);
        let imports = clauses
            .iter()
            .filter(|it| !it.is_export && it.namespace.is_none());
        let same = imports.filter(|it| {
            without_extension(&it.module) == without_extension(wanted.module)
                && it.is_type == wanted.is_type
                && attributes(text, it) == wanted.attributes
        });
        let same: Vec<&Clause> = same.collect();
        let local = local_name(wanted.entry);
        let is_there = same.iter().any(|it| {
            let default = it.default.clone().is_some_and(|it| &text[it] == local);
            default || it.entries.iter().any(|it| it.other == local)
        });
        if is_there {
            return Vec::new();
        }
        let braces = same.into_iter().filter(|_| wanted.kind == Kind::Named);
        let mut braces = braces.map(|clause| beside_others(text, clause, wanted.entry));
        if let Some(added) = braces.find(|it| !it.is_empty()) {
            return added;
        }
        let written = clauses.iter().find_map(|it| Some((it, it.source.clone()?)));
        let quote = written
            .as_ref()
            .map_or("\"", |(_, it)| &text[it.start..it.start + 1]);
        let end = written
            .as_ref()
            .is_none_or(|(it, _)| text[it.span.clone()].ends_with(';'));
        let mut line = wanted.statement(quote, if end { ";" } else { "" });
        if !wanted.above.is_empty() {
            line.insert_str(0, &format!("{}{}", wanted.above, newline(text)));
        }
        vec![place_of_a_line(text, source.program, &line)]
    });
    let mut edits = Edits::default();
    let unread = || vec![(0, format!("import {}\n", wanted.entry))];
    for (at, added) in added.unwrap_or_else(|_| unread()) {
        edits.replace(at..at, added);
    }
    edits.apply(text)
}

/// `text` of `file` with `import "./style.css";`.
pub(super) fn with_silent(text: &str, file: &Path, module: &str) -> String {
    let place = read(text, file, |source| {
        let clauses = clauses(source.program);
        let mut silent = clauses.iter().filter(|it| !it.is_export && it.is_silent());
        let is_there = silent.any(|it| it.module == module);
        let line = format!("import \"{module}\";");
        (!is_there).then(|| place_of_a_line(text, source.program, &line))
    });
    let mut out = text.to_string();
    if let Ok(Some((at, added))) = place {
        out.insert_str(at, &added);
    }
    out
}

/// `text` of `file` with `export { take } from "./b.js";` behind its imports.
pub(super) fn with_export(
    text: &str,
    file: &Path,
    name: &str,
    module: &str,
    is_type: bool,
) -> String {
    let edit = read(text, file, |source| {
        let clauses = clauses(source.program);
        let written = clauses.iter().find_map(|it| Some((it, it.source.clone()?)));
        let quote = written
            .as_ref()
            .map_or("\"", |(_, it)| &text[it.start..it.start + 1]);
        let is_closed = written
            .as_ref()
            .is_none_or(|(it, _)| text[it.span.clone()].ends_with(';'));
        let (kind, end) = (
            if is_type { " type" } else { "" },
            if is_closed { ";" } else { "" },
        );
        let line = format!("export{kind} {{ {name} }} from {quote}{module}{quote}{end}");
        // Behind the others of its kind, when the file has some.
        match clauses
            .iter()
            .rfind(|it| it.is_export && it.source.is_some())
        {
            Some(last) => {
                let at = line_end(text, last.span.end);
                (at, format!("{}{line}", newline(text)))
            }
            None => place_of_a_line(text, source.program, &line),
        }
    });
    let mut out = text.to_string();
    if let Ok((at, added)) = edit {
        out.insert_str(at, &added);
    }
    out
}

pub(super) fn attributes<'t>(text: &'t str, clause: &Clause) -> &'t str {
    clause
        .attributes
        .clone()
        .map_or("", |range| text[range].trim())
}

/// Where `entry` goes in the braces of `clause`, with what goes around it.
pub(super) fn beside_others(text: &str, clause: &Clause, entry: &str) -> Vec<(usize, String)> {
    if let Some(last) = clause.entries.last() {
        let spans: Vec<_> = clause.entries.iter().map(|it| it.span.clone()).collect();
        let end = sign_at(text, last.span.end, '}').unwrap_or(last.span.end);
        return beside(text, &spans, end, entry);
    }
    let source = clause.source.as_ref().map_or(0, |it| it.start);
    let open = sign_at(text, clause.span.start, '{').filter(|open| *open < source);
    match (open, &clause.default) {
        (Some(open), _) => vec![(open + 1, format!(" {entry} "))],
        (None, Some(default)) if !clause.is_type => {
            vec![(default.end, format!(", {{ {entry} }}"))]
        }
        _ => Vec::new(),
    }
}

/// Where a new import `line` goes, with its line break: behind the imports at the top, or behind the
/// header of the file and its directives.
fn place_of_a_line(text: &str, program: &Program, line: &str) -> (usize, String) {
    let is_import = |it: &&Statement| matches!(it, Statement::ImportDeclaration(_));
    let newline = newline(text);
    if let Some(last) = program.body.iter().take_while(is_import).last() {
        let last = range(last.span());
        let at = line_end(text, last.end);
        return (at, format!("{newline}{}{line}", indent(text, last.start)));
    }
    let first = program.body.first().map_or(text.len(), starts_at);
    let above = below_words(text, program);
    let start = with_comments(text, program, first, above);
    let at = below_header(text, program, start, first).max(above);
    // A blank line goes around it, but not below a comment on the file.
    let is_open = at > 0 && !text[..at].ends_with('\n');
    let is_below = !program.directives.is_empty() && above == at;
    let is_near = is_below && !text[..at].ends_with(&format!("{newline}{newline}"));
    let mut before = if is_open { newline } else { "" }.to_string();
    before.push_str(if is_near { newline } else { "" });
    let is_last = text[at..].is_empty() || text[at..].starts_with(['\r', '\n']);
    let after = if is_last { "" } else { newline };
    (at, format!("{before}{line}{newline}{after}"))
}

/// Whether a comment at the top of a file is about the file and not about what comes next.
fn is_header(comment: &str) -> bool {
    let words = [
        "license",
        "copyright",
        "@file",
        "@flow",
        "@ts-",
        "eslint",
        "@jsx",
        "prettier",
    ];
    let small = comment.to_lowercase();
    let is_plain = comment.starts_with("/*") && !comment.starts_with("/**");
    is_plain || words.iter().any(|word| small.contains(word))
}

/// The line below `#!/usr/bin/env node` and `"use strict";`.
fn below_words(text: &str, program: &Program) -> usize {
    let directive = program.directives.last().map(|it| it.span);
    let hashbang = program.hashbang.as_ref().map(|it| it.span);
    let last = directive.or(hashbang);
    last.map_or(0, |span| next_line(text, range(span).end))
}

/// Where the comment on the code at `first` starts, when the comments from `start` on stand above it
/// as the first thing in the file: some of them can be about the whole file.
pub(super) fn below_header(text: &str, program: &Program, start: usize, first: usize) -> usize {
    let above = below_words(text, program).min(start);
    if !text[above..start].trim().is_empty() {
        return start;
    }
    let is_line = |it: &Range<usize>| text[it.clone()].starts_with("//");
    let mut found: Vec<Range<usize>> = Vec::new();
    let comments = program.comments.iter().map(|it| range(it.span));
    for comment in comments.filter(|it| start <= it.start && it.end <= first) {
        match found.last_mut() {
            Some(last) if is_line(last) && is_line(&comment) => last.end = comment.end,
            _ => found.push(comment),
        }
    }
    let mut own = found.into_iter().filter(|it| !is_header(&text[it.clone()]));
    own.next().map_or(first, |it| it.start)
}

/// Where the comments start that stand right above `at`, but not above `top`.
pub(super) fn with_comments(text: &str, program: &Program, at: usize, top: usize) -> usize {
    let mut start = at;
    let comments = program.comments.iter().map(|it| range(it.span));
    let comments: Vec<_> = comments
        .filter(|it| top <= it.start && it.end <= at)
        .collect();
    for comment in comments.into_iter().rev() {
        let between = &text[comment.end..start];
        let is_first = text[line_start(text, comment.start)..comment.start]
            .trim()
            .is_empty();
        if between.matches('\n').count() > 1 || !between.trim().is_empty() || !is_first {
            break;
        }
        start = comment.start;
    }
    start
}

/// The lines of the statement at `span`, or only the statement when others stand on them.
pub(super) fn whole_lines(text: &str, span: Range<usize>) -> Range<usize> {
    let (start, end) = (line_start(text, span.start), line_end(text, span.end));
    let behind = text[span.end..end].trim();
    let is_alone = text[start..span.start].trim().is_empty()
        && (behind.is_empty() || behind.starts_with("//") || behind.starts_with("/*"));
    if is_alone {
        start..next_line(text, span.end)
    } else {
        span
    }
}

/// The comment for a tool in the line above the statement at `start`: `// @ts-ignore`.
pub(super) fn word_above(text: &str, start: usize) -> Option<Range<usize>> {
    let line = line_start(text, start);
    let above = line_start(text, line.checked_sub(1)?)..line;
    let comment = text[above.clone()].trim();
    let words = [
        "@ts-ignore",
        "@ts-expect-error",
        "eslint-disable-next-line",
        "biome-ignore",
    ];
    let is_comment = comment.starts_with("//") || comment.starts_with("/*");
    (is_comment && words.iter().any(|it| comment.contains(it))).then_some(above)
}

/// The lines of an import, with a comment for a tool above it.
pub(super) fn lines_of_import(text: &str, span: Range<usize>) -> Range<usize> {
    let lines = whole_lines(text, span.clone());
    let above = word_above(text, span.start).filter(|_| lines != span);
    above.map_or(lines.start, |it| it.start)..lines.end
}

/// Takes the entries that are `gone` out of `clause`, and its default import when that is too. The
/// whole statement goes with the last one.
pub(super) fn take_out(
    text: &str,
    clause: &Clause,
    gone: impl Fn(&Entry) -> bool,
    is_default: bool,
    edits: &mut Edits,
) {
    let gone: Vec<usize> = (0..clause.entries.len())
        .filter(|index| gone(&clause.entries[*index]))
        .collect();
    let default = clause.default.clone();
    let has_rest = gone.len() < clause.entries.len()
        || clause.namespace.is_some()
        || (default.is_some() && !is_default);
    if !has_rest {
        return edits.cut(lines_of_import(text, clause.span.clone()));
    }
    if let Some(default) = default.clone().filter(|_| is_default) {
        let whole = clause.namespace.as_ref().map(|it| it.start);
        let rest = whole.or_else(|| sign_at(text, default.end, '{'));
        edits.cut(default.start..rest.unwrap_or(default.end));
    }
    let spans: Vec<_> = clause.entries.iter().map(|it| it.span.clone()).collect();
    match default {
        // `import a, { b } from` keeps `a`.
        Some(default) if !gone.is_empty() && gone.len() == spans.len() => {
            let last = &spans[spans.len() - 1];
            let brace = sign_at(text, last.end, '}').map_or(last.end, |at| at + 1);
            edits.cut(default.end..brace);
        }
        _ => {
            for cut in cuts(text, &spans, &gone) {
                edits.cut(cut);
            }
        }
    }
}
