/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use ra_ap_syntax::{AstNode, Edition, ast};
use std::net::SocketAddr;
use std::path::Path;

pub(crate) fn display(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

/// Returns whether `node` can contain nested declarations that `code_move` may move on their own.
///
/// Language servers such as `basedpyright` emit function parameters and local variables as
/// `children` of a `Function` (`12`) or `Method` (`6`) symbol. Descending into callable or
/// value declarations would select a parameter span on the signature line instead of the
/// enclosing function (#1762).
fn can_contain_movable_items(node: &serde_json::Value) -> bool {
    !matches!(
        node.get("kind").and_then(|k| k.as_u64()),
        Some(6 | 7 | 8 | 9 | 12 | 13 | 14 | 22 | 26)
    )
}

/// The line span (1-based, inclusive) of the smallest declaration containing `line`, and the
/// name the analyzer gives it.
pub fn span_at(symbols: &serde_json::Value, line: u32) -> Option<(String, u32, u32)> {
    fn walk(nodes: &[serde_json::Value], line: u32, best: &mut Option<(String, u32, u32)>) {
        for node in nodes {
            let range = node
                .get("range")
                .or_else(|| node.get("location").and_then(|l| l.get("range")));
            if let Some(range) = range
                && let (Some(s), Some(e)) = (
                    range.pointer("/start/line").and_then(|l| l.as_u64()),
                    range.pointer("/end/line").and_then(|l| l.as_u64()),
                )
            {
                let (s, e) = (s as u32 + 1, e as u32 + 1);
                let name = node
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or_default()
                    .to_string();
                if s <= line && line <= e && best.as_ref().is_none_or(|(_, bs, be)| e - s < be - bs)
                {
                    *best = Some((name, s, e));
                }
            }
            if can_contain_movable_items(node)
                && let Some(children) = node.get("children").and_then(|c| c.as_array())
            {
                walk(children, line, best);
            }
        }
    }
    let mut best = None;
    walk(symbols.as_array().map(|a| a.as_slice())?, line, &mut best);
    best
}

/// The first line of the item once its doc comment and attributes are counted as part of it.
///
/// The analyzer's range starts at `fn`/`struct`; a declaration without its `///` and `#[…]`
/// is a different declaration.
pub fn with_doc_comment(text: &str, start: u32) -> u32 {
    super::rust_syntax::item_start(text, start, None, ra_ap_syntax::Edition::CURRENT)
}

/// Where the line starts, behind the mark that a file can have in front of all.
pub(super) fn first_of(text: &str, line: u32) -> usize {
    let mark = text.len() - super::rust_syntax::without_mark(text).len();
    let start = crate::signature::offset_of(text, line, 1).unwrap_or(text.len());
    start.max(mark)
}

/// `text` without lines `start..=end`, and those lines on their own.
///
/// Exactly those lines and no others: the caller adjusts every position below the hole by the
/// number of lines removed, and a cut that also tidied the blank lines around it would make
/// that arithmetic a lie. Whatever blank line is left over is the formatter's business.
pub fn cut(text: &str, start: u32, end: u32) -> (String, String) {
    let s = first_of(text, start);
    let e = crate::signature::offset_of(text, end.saturating_add(1), 1).unwrap_or(text.len());
    let item = text[s..e].strip_suffix('\n').unwrap_or(&text[s..e]);
    let item = item.strip_suffix('\r').unwrap_or(item).to_string();
    let mut out = text.to_string();
    out.replace_range(s..e, "");
    (out, item)
}

/// The lines of the item, with the call of a macro around it that has nothing else, and with the blank
/// ones below that go with it, as one is above it too.
pub(super) fn lines_of(job: &super::execute::Job) -> (u32, u32) {
    let own = first_of(job.source, job.start)..first_of(job.source, job.end + 1);
    let view = super::rust_syntax::unwrapped(job.source, job.edition);
    let (own, _) = view.with_call(job.source, own);
    let line = |at: usize| crate::signature::position_at(job.source, at).map(|(line, _)| line);
    let start = line(own.start).unwrap_or(job.start).min(job.start);
    let is_open = own.end > own.start && job.source[..own.end].ends_with('\n');
    let end = line(own.end).map_or(job.end, |it| if is_open { it - 1 } else { it });
    let end = end.max(job.end);
    let lines: Vec<&str> = job.source.lines().collect();
    let above = (start as usize).checked_sub(2).map(|it| lines[it]);
    let is_blank = |it: &str| it.trim().is_empty();
    // The first one of a block has none above it.
    if !above.is_none_or(|it| is_blank(it) || it.trim_end().ends_with('{')) {
        return (start, end);
    }
    let below = lines[lines.len().min(end as usize)..].iter();
    (
        start,
        end + below.take_while(|it| is_blank(it)).count() as u32,
    )
}

/// `item` appended to `text`, with exactly one blank line between them.
pub fn append_item(text: &str, item: &str) -> String {
    let mut out = text.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    if !out.ends_with("\n\n") {
        out.push('\n');
    }
    out.push_str(item);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// `text` of a module with `item` behind the others, and in front of `mod tests { .. }`. The line ends
/// are those that the file has, or a new one gets from the file `from`.
pub(super) fn with_item(text: &str, item: &str, from: &str, edition: Edition) -> String {
    let like = if text.trim().is_empty() { from } else { text };
    let ending = if like.contains("\r\n") { "\r\n" } else { "\n" };
    let item = item.replace("\r\n", "\n").replace('\n', ending);
    if text.trim().is_empty() {
        return format!("{item}{ending}");
    }
    let tree = super::rust_syntax::parse(text, edition);
    let items: Vec<ast::Item> = tree
        .syntax()
        .children()
        .filter_map(ast::Item::cast)
        .collect();
    let is_tests = |it: &&ast::Item| match it {
        ast::Item::Module(it) if it.item_list().is_some() => {
            let mut attributes = it.syntax().children().filter_map(ast::Attr::cast);
            let is_test = |it: ast::Attr| it.syntax().text().to_string().contains("cfg(test)");
            attributes.any(is_test)
        }
        _ => false,
    };
    let tests = items.iter().rev().take_while(is_tests).count();
    let mut out = text.to_string();
    if tests > 0 {
        use super::rust_syntax::{behind_remark, range, start_of};
        let (others, tests) = items.split_at(items.len() - tests);
        let Some(last) = others.last() else {
            let at = start_of(text, tests[0].syntax());
            out.insert_str(at, &format!("{item}{ending}{ending}"));
            return out;
        };
        // What stands between them is the heading of the tests.
        let at = behind_remark(text, range(last.syntax()).end);
        let is_near = text[at..].trim_start_matches([' ', '\t']).lines().nth(1);
        let gap = match is_near.is_some_and(|it| it.trim().is_empty()) {
            true => "",
            false => ending,
        };
        out.insert_str(at, &format!("{ending}{ending}{item}{gap}"));
        return out;
    }
    out.truncate(text.trim_end().len());
    format!("{out}{ending}{ending}{item}{ending}")
}

/// Move references use the same UTF-16 columns and CRLF line breaks as every LSP query.
pub(crate) fn offset_of(text: &str, line: u32, col: u32) -> Option<usize> {
    crate::signature::offset_of(text, line, col)
}

pub(super) async fn resolve_type_def(
    remote: SocketAddr,
    root: &Path,
    file: &Path,
    (line, col): (u32, u32),
) -> Option<(String, u64, u64)> {
    let uri = url::Url::from_file_path(file).ok()?.to_string();
    let val = crate::tools::execute_lsp_query(
        remote,
        root,
        file,
        "textDocument/definition",
        serde_json::json!({
            "textDocument": { "uri": uri },
            "position": { "line": line.saturating_sub(1), "character": col.saturating_sub(1) },
        }),
    )
    .await
    .ok()?;
    let item = if let Some(arr) = val.as_array() {
        arr.first()?
    } else {
        &val
    };
    let target_uri = item
        .get("targetUri")
        .or_else(|| item.get("uri"))
        .and_then(|v| v.as_str())?
        .to_string();
    let start = item
        .pointer("/targetSelectionRange/start")
        .or_else(|| item.pointer("/range/start"))?;
    Some((
        target_uri,
        start.get("line")?.as_u64()?,
        start.get("character")?.as_u64()?,
    ))
}
