/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! Taking statements and names out of a Python file, and putting one behind another.

use std::ops::Range;

use super::module::Import;
use super::place::is_import;
use super::read::{Node, Source, around, field, span, statements};
use crate::move_polyglot::edits::{Edits, line_end, line_start, newline, next_line};
use crate::move_polyglot::entries::cuts;

/// The node of an import.
pub(super) fn node_of<'t>(source: &Source<'t>, import: &Import) -> Option<Node<'t>> {
    let node = source
        .root
        .descendant_for_byte_range(import.span.start, import.span.end)?;
    let mut nodes = [node].into_iter().chain(around(node));
    nodes.find(|it| span(*it) == import.span && is_import(it))
}

/// Takes a statement out, with its line when nothing else is on it. A block does not stay empty.
pub(super) fn take_statement(source: &Source, node: Node, edits: &mut Edits) {
    let (text, whole) = (source.text, span(node));
    let block = node.parent().filter(|it| it.kind() == "block");
    if let Some(block) = block.filter(|it| statements(*it).len() == 1) {
        let owner = block.parent().filter(|it| {
            let is_all = field(*it, "alternative").is_none() && it.kind() == "if_statement";
            let condition = field(*it, "condition").map_or("", |it| source.text_of(it));
            is_all && condition.ends_with("TYPE_CHECKING")
        });
        return match owner {
            Some(owner) => take_statement(source, owner, edits),
            None => edits.replace(whole, "pass"),
        };
    }
    let (start, end) = (line_start(text, whole.start), line_end(text, whole.end));
    let behind = text[whole.end..end].trim();
    let is_first = text[start..whole.start].trim().is_empty();
    // `from .a import take;`
    let last = behind.strip_prefix(';').unwrap_or(behind).trim_start();
    if is_first && (last.is_empty() || last.starts_with('#')) {
        return edits.cut(with_blanks(text, start..next_line(text, whole.end)));
    }
    // `from .a import take; VERSION = 1`
    match node
        .next_named_sibling()
        .filter(|_| behind.starts_with(';'))
    {
        Some(next) if next.start_byte() < end => edits.cut(whole.start..next.start_byte()),
        _ => {
            let before = node.prev_named_sibling().map(|it| it.end_byte());
            edits.cut(before.filter(|it| *it >= start).unwrap_or(whole.start)..whole.end);
        }
    }
}

/// `lines` with the smaller one of the groups of blank lines above and below them, and with both at
/// the start of a block and at the end of a file.
pub(super) fn with_blanks(text: &str, lines: Range<usize>) -> Range<usize> {
    let (mut top, mut above) = (lines.start, 0);
    while top > 0 {
        let line = line_start(text, top - 1);
        if !text[line..top].trim().is_empty() {
            break;
        }
        (top, above) = (line, above + 1);
    }
    let (mut end, mut below) = (lines.end, 0);
    while end < text.len() {
        let line = next_line(text, end);
        if !text[end..line].trim().is_empty() {
            break;
        }
        (end, below) = (line, below + 1);
    }
    let is_first = top == 0 || text[..top].trim_end().ends_with(':');
    match () {
        () if is_first || end == text.len() => top..end,
        () if above > below => lines.start..end,
        () => top..lines.end,
    }
}

/// Takes the entries that are `gone` out of `import`. The statement goes with the last one.
pub(super) fn take_entries(
    source: &Source,
    import: &Import,
    gone: impl Fn(usize) -> bool,
    edits: &mut Edits,
) {
    let gone: Vec<usize> = (0..import.entries.len()).filter(|it| gone(*it)).collect();
    if gone.len() == import.entries.len() {
        if let Some(node) = node_of(source, import) {
            take_statement(source, node, edits);
        }
        return;
    }
    let spans: Vec<_> = import.entries.iter().map(|it| it.span.clone()).collect();
    for cut in cuts(source.text, &spans, &gone) {
        edits.cut(cut);
    }
}

/// Whether a comment tells a linter or a type checker something.
fn is_told(comment: &str) -> bool {
    let words = ["noqa", "type: ignore", "pyright: ignore"];
    words.iter().any(|it| comment.contains(it))
}

/// Puts `line` behind the statement of `import`, in the same block, with the `remark` that stood
/// behind the item there.
pub(super) fn put_behind(
    source: &Source,
    import: &Import,
    (line, remark): (&str, &str),
    edits: &mut Edits,
) {
    let text = source.text;
    let (start, end) = (
        line_start(text, import.span.start),
        line_end(text, import.span.end),
    );
    let behind = text[import.span.end..end].trim();
    let indent = &text[start..import.span.start];
    let is_alone = indent.trim().is_empty() && (behind.is_empty() || behind.starts_with('#'));
    // What is told of the one line holds for the other. For a list over several lines it stands
    // behind the parenthesis.
    let first = &text[import.span.start..line_end(text, import.span.start)];
    let first = first.find('#').map_or("", |at| first[at..].trim_end());
    let told = [behind, first].into_iter().find(|it| is_told(it));
    let told = told.filter(|_| !line.contains('#') && !is_told(remark));
    let told = told.map(|it| format!("  {it}")).unwrap_or_default();
    match is_alone {
        true => edits.replace(
            end..end,
            format!("{}{indent}{line}{remark}{told}", newline(text)),
        ),
        // The rest of the line can need it.
        false => edits.replace(import.span.end..import.span.end, format!("; {line}")),
    }
}
