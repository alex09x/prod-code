/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Takes a part of an import out of a file.

use crate::move_item::preamble::preamble_end;
use crate::move_item::rust_syntax::{
    behind_comments, behind_remark, line_end, line_start, range, start_of, unwrapped, without_mark,
};
use crate::move_module::branch_to_cut;
use ra_ap_syntax::{AstNode, Edition, ast};
use std::ops::Range;

/// `text` without the part of an import that starts at `at`, and what has become of the statement.
/// One that has nothing else goes with its attributes.
pub(in crate::move_item) fn without(
    text: &str,
    at: usize,
    edition: Edition,
) -> Option<(String, String)> {
    let tree = unwrapped(text, edition).tree;
    let mut trees = tree.syntax().descendants().filter_map(ast::UseTree::cast);
    let mut part =
        trees.find(|it| range(it.syntax()).start == at && it.use_tree_list().is_none())?;
    let import = part.syntax().ancestors().find_map(ast::Use::cast)?;
    let span = range(import.syntax());
    let word = usize::from(import.use_token()?.text_range().start());
    let before = text[word..span.end].to_string();
    let mut out = text.to_string();
    loop {
        if let Some(cut) = branch_to_cut(text, &part) {
            let gone = cut.len();
            out.replace_range(cut, "");
            let after = without_braces(&out[word..span.end - gone], "", edition);
            let note = format!("narrowed `{before}` to `{after}`");
            return Some((out, note));
        }
        let above = part
            .syntax()
            .ancestors()
            .skip(1)
            .find_map(ast::UseTree::cast);
        let Some(above) = above else { break };
        part = above;
    }
    let lines = with_call(text, lines_of(text, &import), edition);
    out.replace_range(lines, "");
    Some((out, format!("dropped `{before}`")))
}

/// These lines of an import with the call of a macro around them that has nothing else, when nobody has
/// written a comment above that: `cfg_net! { use a::B; }`.
fn with_call(text: &str, lines: Range<usize>, edition: Edition) -> Range<usize> {
    let (whole, above) = unwrapped(text, edition).with_call(text, lines.clone());
    match whole == lines || !above.is_empty() {
        true => lines,
        false => with_blank(text, whole),
    }
}

/// The lines of the import that has a part at `at`, with the remarks on it.
pub(in crate::move_item) fn import_at(
    text: &str,
    at: usize,
    edition: Edition,
) -> Option<Range<usize>> {
    let tree = unwrapped(text, edition).tree;
    let mut all = tree.syntax().descendants().filter_map(ast::Use::cast);
    let import = all.find(|it| range(it.syntax()).contains(&at))?;
    Some(lines_of(text, &import))
}

/// The lines that go with an import: the remark on it, and a blank one that would be too many.
fn lines_of(text: &str, import: &ast::Use) -> Range<usize> {
    let own = behind_comments(import.syntax());
    let line = line_start(text, own);
    let remark = behind_remark(text, range(import.syntax()).end);
    let end = line_end(text, remark);
    let start = match text[line..own].trim().is_empty() {
        true => line_start(text, above(text, import, end)),
        false => own,
    };
    with_blank(text, start..end)
}

/// The same with the blank line below, when two would come together, or one be the first.
fn with_blank(text: &str, Range { start, mut end }: Range<usize>) -> Range<usize> {
    let line = line_start(text, start);
    let is_blank = |it: &str| it.trim().is_empty();
    let is_open = |it: &str| is_blank(it) || it.trim_end().ends_with('{');
    let below = text[end..].split_inclusive('\n').next();
    let above = without_mark(&text[..start]);
    if above.lines().next_back().is_none_or(is_open) && start == line {
        end += below.filter(|it| is_blank(it)).map_or(0, str::len);
    }
    // `{ use a; go() }` keeps one of the two blanks around it.
    if start != line && text[..start].ends_with(' ') && text[end..].starts_with(' ') {
        end += 1;
    }
    start..end
}

/// Where the comment starts that is about the import alone, or the import itself. It ends at `end` with
/// its line. The head of the file stays, and so does a heading of the imports below.
fn above(text: &str, import: &ast::Use, end: usize) -> usize {
    let own = behind_comments(import.syntax());
    let start = start_of(text, import.syntax());
    let below = text[end..].lines().next().unwrap_or_default().trim_start();
    let is_heading = below.starts_with("use ") || below.starts_with("pub");
    match start < preamble_end(text) || is_heading {
        true => own,
        false => start,
    }
}

/// `text` without braces around a name that a move has left alone in them: `use a::{One};`. Those
/// that the text `before` has stay.
pub(crate) fn without_braces(text: &str, before: &str, edition: Edition) -> String {
    let mut out = text.to_string();
    while let Some((span, one)) = needless_braces(&out, before, edition) {
        out.replace_range(span, &one);
    }
    out
}

fn needless_braces(text: &str, before: &str, edition: Edition) -> Option<(Range<usize>, String)> {
    let tree = unwrapped(text, edition).tree;
    let mut lists = tree
        .syntax()
        .descendants()
        .filter_map(ast::UseTreeList::cast);
    lists.find_map(|list| {
        let span = range(list.syntax());
        let mut trees = list.use_trees();
        let (Some(one), None) = (trees.next(), trees.next()) else {
            return None;
        };
        let inner = range(one.syntax());
        let around = [&text[span.start..inner.start], &text[inner.end..span.end]].concat();
        let is_alone = around
            .chars()
            .all(|it| it.is_whitespace() || "{},".contains(it));
        // `a::{self as b}` says something else than `a`.
        let is_name = !text[inner.clone()].starts_with("self");
        let import = list.syntax().ancestors().find_map(ast::Use::cast)?;
        let whole = behind_comments(import.syntax())..range(import.syntax()).end;
        let is_new = !before.contains(&text[whole]);
        // `use crate::a::{self};` is `use crate::a;`, and `use serde::{self};` stays as it is.
        let tree = list.syntax().parent().and_then(ast::UseTree::cast);
        let path = tree
            .and_then(|it| it.path())
            .filter(|it| it.qualifier().is_some());
        if is_alone && is_new && &text[inner.clone()] == "self" {
            let start = range(path?.syntax()).end;
            return Some((start..span.end, String::new()));
        }
        (is_alone && is_name && is_new).then(|| (span, text[inner].to_string()))
    })
}
