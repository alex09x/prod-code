/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Remove only bindings of the arriving module in its exact destination scope.

use crate::move_item::rust_syntax::{parse, range};
use anyhow::{Context, Result};
use ra_ap_syntax::{AstNode, Edition, ast, ast::HasName};
use std::ops::Range;

/// A reference inside a use tree carries its suffix and alias with it. Detach a grouped
/// branch into its own use at the same lexical scope instead of dropping its binding.
pub(crate) fn rewrite_reference(
    text: &str,
    offset: usize,
    new_path: &str,
    edition: Edition,
) -> Option<String> {
    let source = parse(text, edition);
    let segment = source
        .syntax()
        .descendants()
        .filter_map(ast::PathSegment::cast)
        .find(|s| range(s.syntax()).start == offset)?;
    let tree = segment.syntax().ancestors().find_map(ast::UseTree::cast)?;
    let import = tree.syntax().ancestors().find_map(ast::Use::cast)?;
    let path = tree.path()?;
    let start = range(path.syntax()).start;
    let end = range(segment.syntax()).end;
    if !tree
        .syntax()
        .parent()
        .is_some_and(|n| ast::UseTreeList::can_cast(n.kind()))
    {
        let mut out = text.to_string();
        out.replace_range(start..end, new_path);
        return Some(out);
    }
    let span = range(tree.syntax());
    let mut branch = text[span.clone()].to_string();
    branch.replace_range(start - span.start..end - span.start, new_path);
    let root_tree = import.use_tree()?;
    let import_span = range(import.syntax());
    let prefix = &text[import_span.start..range(root_tree.syntax()).start];
    let statement = format!("{prefix}{branch};");
    // Collapse empty ancestor groups when this was their only branch.
    let mut remove = tree;
    loop {
        if let Some(cut) = branch_to_cut(text, &remove) {
            let line = text[..import_span.start].rfind('\n').map_or(0, |at| at + 1);
            let indent = &text[line..import_span.start];
            let indent = if indent.trim().is_empty() { indent } else { "" };
            let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
            let mut out = text.to_string();
            out.insert_str(import_span.end, &format!("{ending}{indent}{statement}"));
            out.replace_range(cut, "");
            return Some(out);
        }
        let list = remove.syntax().parent().and_then(ast::UseTreeList::cast)?;
        remove = list.syntax().parent().and_then(ast::UseTree::cast)?;
        if remove == root_tree {
            let mut out = text.to_string();
            out.replace_range(import_span, &statement);
            return Some(out);
        }
    }
}

/// What to take out of `text` for `tree` to leave its braces, with a comma and the blanks beside it.
/// `None` when nothing else is in them.
fn branch_to_cut(text: &str, tree: &ast::UseTree) -> Option<Range<usize>> {
    let list = tree.syntax().parent().and_then(ast::UseTreeList::cast)?;
    if list.use_trees().count() < 2 {
        return None;
    }
    let removed = range(tree.syntax());
    let commas = list.syntax().children_with_tokens();
    let commas = commas.filter_map(|part| part.into_token());
    let commas = commas.filter(|token| token.text() == ",");
    let commas: Vec<Range<usize>> = commas.map(|token| token.text_range().into()).collect();
    let behind = commas.iter().find(|comma| comma.start >= removed.end);
    let in_front = || commas.iter().rev().find(|comma| comma.end <= removed.start);
    let comma = behind.or_else(in_front)?;
    let mut cut = removed.start.min(comma.start)..removed.end.max(comma.end);
    let rest = &text[cut.end..];
    let next = rest.trim_start();
    // The blanks behind the comma go too, or those in front of the last branch.
    if next.starts_with('}') {
        cut.start = text[..cut.start].trim_end().len();
    } else {
        cut.end += rest.len() - next.len();
    }
    Some(cut)
}

/// Whether `tree` is the `self` in `use a::Kind::{self, One};`.
pub(crate) fn is_self(tree: &ast::UseTree) -> bool {
    let is_self = |path: ast::Path| {
        path.qualifier().is_none() && path.segment().is_some_and(|it| it.self_token().is_some())
    };
    tree.rename().is_none() && tree.path().is_some_and(is_self)
}

/// `text` without the `self` in an import `use path::{self, One};` at its top. The file declares the
/// last name of `path` itself.
pub(crate) fn without_self_of(text: &str, path: &str) -> String {
    let mut out = text.to_string();
    let imports = parse(text, Edition::CURRENT);
    let imports: Vec<ast::Use> = imports
        .syntax()
        .children()
        .filter_map(ast::Use::cast)
        .collect();
    for import in imports.iter().rev() {
        let tree = import.use_tree();
        let tree = tree.filter(|tree| tree.path().is_some_and(|it| it.syntax().text() == path));
        let list = tree.and_then(|tree| tree.use_tree_list());
        let Some(itself) = list.and_then(|list| list.use_trees().find(is_self)) else {
            continue;
        };
        out.replace_range(
            branch_to_cut(text, &itself).unwrap_or(range(import.syntax())),
            "",
        );
    }
    out
}

pub(super) fn remove_arriving_imports(
    text: &str,
    scope: Range<usize>,
    parent: &[String],
    old: &[String],
    new: &[String],
    edition: Edition,
) -> Result<String> {
    let source = parse(text, edition);
    let container = source
        .syntax()
        .descendants()
        .find(|n| {
            range(n) == scope
                && (ast::SourceFile::can_cast(n.kind()) || ast::ItemList::can_cast(n.kind()))
        })
        .context("destination import scope changed; nothing was written")?;
    let mut edits = Vec::new();
    for import in container.children().filter_map(ast::Use::cast) {
        let Some(tree) = import.use_tree() else {
            continue;
        };
        if prune(&tree, &[], parent, old, new, &mut edits)? {
            edits.push(range(import.syntax()));
        }
    }
    edits.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
    let mut spans: Vec<Range<usize>> = Vec::new();
    for span in edits {
        if spans.last().is_none_or(|r| r.end <= span.start) {
            spans.push(span);
        }
    }
    let mut out = text.to_string();
    for span in spans.into_iter().rev() {
        out.replace_range(span, "");
    }
    Ok(out)
}

fn prune(
    tree: &ast::UseTree,
    prefix: &[String],
    parent: &[String],
    old: &[String],
    new: &[String],
    edits: &mut Vec<Range<usize>>,
) -> Result<bool> {
    let mut path = prefix.to_vec();
    if let Some(p) = tree.path() {
        path.extend(
            p.syntax()
                .descendants()
                .filter_map(ast::PathSegment::cast)
                .map(|s| s.syntax().text().to_string()),
        );
    }
    if let Some(list) = tree.use_tree_list() {
        let children: Vec<_> = list.use_trees().collect();
        let mut removed = Vec::new();
        for child in &children {
            removed.push(prune(child, &path, parent, old, new, edits)?);
        }
        if removed.iter().all(|v| *v) {
            return Ok(true);
        }
        let commas: Vec<_> = list
            .syntax()
            .children_with_tokens()
            .filter_map(|n| n.into_token())
            .filter(|t| t.text() == ",")
            .map(|t| usize::from(t.text_range().start())..usize::from(t.text_range().end()))
            .collect();
        // Each removed leaf consumes its following comma, or the previous comma when last.
        // Deduplication above handles adjacent removed leaves without touching other names.
        for (_, child) in children.iter().enumerate().filter(|(i, _)| removed[*i]) {
            let span = range(child.syntax());
            if let Some(comma) = commas
                .iter()
                .find(|r| r.start >= span.end)
                .or_else(|| commas.iter().rev().find(|r| r.end <= span.start))
            {
                edits.push(comma.clone());
            }
            edits.push(span);
        }
        return Ok(false);
    }
    if tree.star_token().is_some() {
        return Ok(false);
    }
    let binding = tree
        .rename()
        .map(|r| {
            r.name()
                .map_or_else(|| "_".to_string(), |n| n.text().to_string())
        })
        .or_else(|| path.iter().rev().find(|p| p.as_str() != "self").cloned());
    if binding.as_ref() != new.last() {
        return Ok(false);
    }
    // A trailing grouped self imports the prefix itself, rather than a module named self.
    if path.last().is_some_and(|p| p == "self") {
        path.pop();
    }
    let resolved = match path.first().map(String::as_str) {
        Some("crate") => path[1..].to_vec(),
        Some("self") => parent.iter().chain(&path[1..]).cloned().collect(),
        Some("super") => {
            let supers = path.iter().take_while(|p| p.as_str() == "super").count();
            anyhow::ensure!(
                supers <= parent.len(),
                "import escapes destination Cargo root; nothing was written"
            );
            parent[..parent.len() - supers]
                .iter()
                .chain(&path[supers..])
                .cloned()
                .collect()
        }
        _ => path,
    };
    anyhow::ensure!(
        resolved == old || resolved == new,
        "destination import binds the arriving module name to another path; nothing was written"
    );
    Ok(true)
}
