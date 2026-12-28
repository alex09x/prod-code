/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Syntax and original byte ranges for Rust moves. Syntax never supplies crate identity.

use anyhow::{Context, Result};
use ra_ap_syntax::{AstNode, Edition, SourceFile, SyntaxKind, SyntaxNode, ast};
use std::{ops::Range, path::Path};

mod conditions;
mod configuration;
mod modules;
mod paths;
mod truth;
mod unwrapped;
pub(crate) use conditions::{
    are_apart, either, exclude, is_never, of as condition_of, opposite, without_implied,
};
pub(crate) use configuration::{Condition, active_path_literals, condition_at};
pub(crate) use modules::{
    Declaration, Part, all_declarations, declaration, declarations, files_of, module_name, parts,
};
pub(super) use paths::in_visibility;
pub(crate) use paths::rebase_super;
pub(crate) use unwrapped::{Unwrapped, is_known, macro_of, unwrapped};

pub(crate) fn edition(file: &Path) -> Edition {
    for dir in file.ancestors().skip(1) {
        let Ok(text) = std::fs::read_to_string(dir.join("Cargo.toml")) else {
            continue;
        };
        let Ok(manifest) = toml::from_str::<toml::Value>(&text) else {
            continue;
        };
        let Some(package) = manifest.get("package") else {
            continue;
        };
        if let Some(value) = package.get("edition").and_then(|e| e.as_str()) {
            return value.parse().unwrap_or(Edition::Edition2015);
        }
        if package
            .get("edition")
            .and_then(|e| e.get("workspace"))
            .and_then(|w| w.as_bool())
            == Some(true)
        {
            for ancestor in dir.ancestors() {
                let Ok(text) = std::fs::read_to_string(ancestor.join("Cargo.toml")) else {
                    continue;
                };
                let Ok(doc) = toml::from_str::<toml::Value>(&text) else {
                    continue;
                };
                if let Some(value) = doc
                    .get("workspace")
                    .and_then(|w| w.get("package"))
                    .and_then(|p| p.get("edition"))
                    .and_then(|e| e.as_str())
                {
                    return value.parse().unwrap_or(Edition::Edition2015);
                }
            }
        }
        return Edition::Edition2015;
    }
    Edition::Edition2015
}

pub(crate) fn parse(text: &str, edition: Edition) -> SourceFile {
    // The parser takes the mark for code, and no attribute of the file counts behind that.
    let plain = text.strip_prefix(BOM).map(|it| format!("   {it}"));
    SourceFile::parse(plain.as_deref().unwrap_or(text), edition).tree()
}

pub(crate) fn range(node: &SyntaxNode) -> Range<usize> {
    let r = node.text_range();
    usize::from(r.start())..usize::from(r.end())
}

/// The item whose name is on this line, and is `name` when somebody knows it: one line can have a trait
/// and its functions.
pub(crate) fn item_at(
    text: &str,
    line: u32,
    name: Option<&str>,
    edition: Edition,
) -> Option<SyntaxNode> {
    let start = crate::signature::offset_of(text, line, 1)?;
    let end = text[start..].find('\n').map_or(text.len(), |n| start + n);
    unwrapped(text, edition)
        .tree
        .syntax()
        .descendants()
        .filter(|n| ast::Item::can_cast(n.kind()) && range(n).start <= end && range(n).end > start)
        // Native symbols start at the declaration name, possibly after split visibility.
        .filter(|n| {
            n.children().find_map(ast::Name::cast).is_some_and(|own| {
                let r = range(own.syntax());
                let is_it = name.is_none_or(|name| own.text() == name);
                is_it && r.start >= start && r.start <= end
            })
        })
        .min_by_key(|n| range(n).len())
}

/// The item at `line:col`: the one with its name there, or else the smallest one around that place.
fn item_around(
    text: &str,
    (line, col): (u32, u32),
    edition: Edition,
) -> Option<(SyntaxNode, bool)> {
    let at = crate::signature::offset_of(text, line, col)?;
    let name = |node: &SyntaxNode| Some(range(node.children().find_map(ast::Name::cast)?.syntax()));
    let tree = unwrapped(text, edition).tree;
    let items = tree.syntax().descendants();
    let items = items.filter(|it| ast::Item::can_cast(it.kind()) && name(it).is_some());
    let items: Vec<SyntaxNode> = items.collect();
    let is_named = |it: &&SyntaxNode| name(it).is_some_and(|it| it.contains(&at));
    if let Some(node) = items.iter().find(is_named) {
        return Some((node.clone(), true));
    }
    let around = items.into_iter();
    let around = around.filter(|it| range(it).start <= at && at <= range(it).end);
    Some((around.min_by_key(|it| range(it).len())?, false))
}

/// The macro whose call has the place, `bitflags` for one in `bitflags! { struct Options { .. } }`.
pub(super) fn call_at(text: &str, at: usize, edition: Edition) -> Option<String> {
    let tree = unwrapped(text, edition).tree;
    let mut calls = tree.syntax().descendants().filter_map(ast::MacroCall::cast);
    let call = calls.find(|it| {
        let tokens = it.token_tree();
        tokens.is_some_and(|it| range(it.syntax()).contains(&at))
    });
    Some(call?.path()?.syntax().text().to_string())
}

/// The name and the first and last line of the declaration at `line:col` of `text` as it is now, by the
/// syntax alone, and whether its name is there. The outline of the analyzer can describe the file as it
/// was before an earlier move.
pub(crate) fn declaration_span_at(
    text: &str,
    place: (u32, u32),
    edition: Edition,
) -> Option<((String, u32, u32), bool)> {
    let line_of = |offset: usize| text[..offset].bytes().filter(|b| *b == b'\n').count() as u32 + 1;
    let (node, is_named) = item_around(text, place, edition)?;
    let name = node.children().find_map(ast::Name::cast)?;
    let end = range(&node).end.saturating_sub(1).max(range(&node).start);
    let lines = (line_of(range(name.syntax()).start), line_of(end));
    Some(((name.text().to_string(), lines.0, lines.1), is_named))
}

/// Where the item starts with the comments that are about it. The tree gives it one that stands behind
/// other code, too, and in a file with CRLF those above a blank line.
pub(crate) fn start_of(text: &str, item: &SyntaxNode) -> usize {
    let mut start = range(item).start;
    let leading = item
        .children_with_tokens()
        .map_while(|it| it.into_token())
        .take_while(|it| it.kind().is_trivia());
    let mut is_behind_code = false;
    for token in leading {
        let span: Range<usize> = token.text_range().into();
        match token.kind() == SyntaxKind::COMMENT {
            true => {
                let above = text[line_start(text, span.start)..span.start].trim();
                is_behind_code = !above.is_empty();
                if is_behind_code {
                    start = span.end;
                }
            }
            false => {
                let is_blank = token.text().matches('\n').count() > 1;
                if is_behind_code || is_blank {
                    start = span.end;
                }
                is_behind_code = false;
            }
        }
    }
    start
}

/// Where a declaration starts in the file `text` with the comments that are about it. The tree of code in
/// a macro does not have that, so the text tells what stands between them. The notice of the file stays.
pub(crate) fn own_start(text: &str, item: &SyntaxNode) -> usize {
    let mut start = behind_comments(item);
    let leading = item.children_with_tokens();
    let leading = leading.map_while(|it| it.into_token());
    let leading: Vec<_> = leading.take_while(|it| it.kind().is_trivia()).collect();
    let comments = leading.iter().rev();
    for token in comments.filter(|it| it.kind() == SyntaxKind::COMMENT) {
        let span: Range<usize> = token.text_range().into();
        let between = &text[span.end..start];
        let is_near = between.trim().is_empty() && between.matches('\n').count() <= 1;
        let is_first = text[line_start(text, span.start)..span.start]
            .trim()
            .is_empty();
        if !is_near || !is_first {
            break;
        }
        start = span.start;
    }
    let head = super::preamble::notice(text).map_or(0, |it| {
        let at = text.find(&it).unwrap_or(0);
        at + it.len()
    });
    start.max(head.min(behind_comments(item)))
}

/// Where the `impl` whose word is at `at` starts, with its attributes and comments.
pub(crate) fn start_of_impl(text: &str, at: usize) -> usize {
    let tree = unwrapped(text, Edition::CURRENT).tree;
    let mut all = tree.syntax().descendants().filter_map(ast::Impl::cast);
    let own = all.find(|it| {
        let word = it.impl_token();
        word.is_some_and(|it| usize::from(it.text_range().start()) == at)
    });
    own.map_or(at, |it| start_of(text, it.syntax()))
}

const BOM: char = '\u{feff}';

/// The line on which the item starts, with its comments.
pub(crate) fn item_start(text: &str, line: u32, name: Option<&str>, edition: Edition) -> u32 {
    item_at(text, line, name, edition).map_or(line, |node| {
        text[..start_of(text, &node)]
            .bytes()
            .filter(|b| *b == b'\n')
            .count() as u32
            + 1
    })
}

/// `pub`, or `pub(crate)`, of an item.
pub(crate) fn visibility(item: &SyntaxNode) -> Option<String> {
    let visibility = item.children().find_map(ast::Visibility::cast)?;
    Some(visibility.syntax().text().to_string())
}

/// The same for the one at `line:col`.
pub(crate) fn visibility_at(text: &str, place: (u32, u32), edition: Edition) -> Option<String> {
    visibility(&item_around(text, place, edition)?.0)
}

/// Whether what is declared at `line:col` belongs to an `impl`.
pub(crate) fn is_in_impl(text: &str, place: (u32, u32), edition: Edition) -> bool {
    let item = item_around(text, place, edition);
    let list = item.and_then(|(it, _)| it.parent());
    let around = list.and_then(|it| it.parent());
    around.is_some_and(|it| ast::Impl::can_cast(it.kind()))
}

/// The current planner cuts whole lines so reference coordinates below the cut remain exact.
/// Refuse a cut that would also remove another same-line declaration, even when forced.
pub(crate) fn ensure_whole_lines(
    text: &str,
    line: u32,
    name: &str,
    edition: Edition,
) -> Result<()> {
    let node = item_at(text, line, Some(name), edition);
    let node = node.with_context(|| {
        format!("`{name}` is not declared on line {line} of the file; nothing was written")
    })?;
    let span = start_of(text, &node)..range(&node).end;
    let prefix = &text[line_start(text, span.start)..span.start];
    let tail = &text[span.end
        ..text[span.end..]
            .find('\n')
            .map_or(text.len(), |n| span.end + n)];
    anyhow::ensure!(
        prefix.trim().is_empty() && (tail.trim().is_empty() || tail.trim_start().starts_with("//")),
        "`{name}` shares a line with other code, which would go along with it. Give them lines of \
         their own first (`cargo fmt` does); nothing was written"
    );
    Ok(())
}

pub(crate) fn line_start(text: &str, at: usize) -> usize {
    let first = || text.len() - without_mark(text).len();
    let at = text.floor_char_boundary(at);
    text[..at].rfind('\n').map_or_else(first, |n| n + 1).min(at)
}

/// `text` behind the mark that some editors write at the start of a file.
pub(crate) fn without_mark(text: &str) -> &str {
    text.strip_prefix(BOM).unwrap_or(text)
}

pub(crate) fn line_end(text: &str, at: usize) -> usize {
    // Do not consume a following declaration on the same physical line.
    let tail = &text[at..];
    let end = tail.find('\n').map_or(text.len(), |n| at + n + 1);
    if text[at..end].trim().is_empty() {
        end
    } else {
        at
    }
}

/// Where something new goes behind what ends at `at`: a comment on the same line belongs to that.
pub(crate) fn behind_remark(text: &str, at: usize) -> usize {
    let rest = text[at..].split(['\r', '\n']).next().unwrap_or_default();
    let remark = rest.trim();
    let is_closed = || remark.find("*/").is_some_and(|it| it + 2 == remark.len());
    let is_one =
        remark.is_empty() || remark.starts_with("//") || (remark.starts_with("/*") && is_closed());
    if is_one { at + rest.len() } else { at }
}

/// The item in `text` whose attributes start at `at`.
pub(crate) fn item_at_start(text: &str, at: usize) -> Option<SyntaxNode> {
    let tree = unwrapped(text, Edition::CURRENT).tree;
    let mut items = tree.syntax().descendants();
    items.find(|it| ast::Item::can_cast(it.kind()) && behind_comments(it) == at)
}

/// Where an item starts, without the comments above it.
pub(crate) fn behind_comments(item: &SyntaxNode) -> usize {
    let mut parts = item.children_with_tokens();
    let first = parts.find(|it| !it.kind().is_trivia());
    first.map_or(range(item).start, |it| it.text_range().start().into())
}

/// The same without its documentation.
pub(crate) fn behind_docs(item: &SyntaxNode) -> usize {
    let mut parts = item.children_with_tokens();
    let first = parts.find(|it| {
        let text = it.to_string();
        let is_text = ["///", "/**"].iter().any(|sign| text.starts_with(sign));
        !it.kind().is_trivia() && !is_text
    });
    first.map_or(range(item).start, |it| it.text_range().start().into())
}

pub(crate) fn read(file: &Path) -> Result<String> {
    std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))
}
