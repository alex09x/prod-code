/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A verified declaration already identifies the item. A second LSP lookup
//! can block on a cold index or redirect an impl method to the trait.

use super::body::{numbered_lines, with_leading_docs};
use crate::tools::symbols::sources::{byte_at_utf16, find_identifier_on_line};
use anyhow::Result;
use ra_ap_syntax::{AstNode, Edition, SourceFile, ast};
use std::path::Path;

pub(super) struct Declaration {
    text: String,
    range: ra_ap_syntax::TextRange,
}

impl Declaration {
    pub(super) fn body(&self) -> String {
        let start = usize::from(self.range.start());
        let end = usize::from(self.range.end());
        let first = self.text[..start].bytes().filter(|&b| b == b'\n').count();
        let last = first + self.text[start..end].lines().count().saturating_sub(1);
        let lines: Vec<_> = self.text.lines().collect();
        numbered_lines(&lines, with_leading_docs(&lines, first), last)
    }
}

pub(super) fn declaration(
    root: &Path,
    path: &Path,
    line: u32,
    col: u32,
    symbol: Option<&str>,
) -> Result<Option<Declaration>> {
    if path.extension().is_none_or(|e| e != "rs") || !path.starts_with(root) {
        return Ok(None);
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(None);
    };
    let mut rows = text.split_inclusive('\n');
    let start: usize = rows
        .by_ref()
        .take(line.saturating_sub(1) as usize)
        .map(str::len)
        .sum();
    let row = rows.next();
    let expected = symbol
        .and_then(|s| s.rsplit("::").next())
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '_'));
    if let Some(name) = expected
        && row.is_none_or(|r| find_identifier_on_line(r, name).is_none())
    {
        anyhow::bail!(
            "stale Rust index: `{name}` is absent at {}:{line}. Refresh the index or supply the current position.",
            path.display()
        );
    }
    let Some(row) = row.filter(|r| r.contains("fn") || symbol.is_some()) else {
        return Ok(None);
    };
    let Some(column) = byte_at_utf16(row, col.saturating_sub(1)) else {
        return Ok(None);
    };
    let offset = start + column;
    let file = SourceFile::parse(&text, Edition::CURRENT);
    let Some(name) = file
        .syntax_node()
        .descendants()
        .filter_map(ast::Name::cast)
        .find(|name| {
            let range = name.syntax().text_range();
            (usize::from(range.start())..usize::from(range.end())).contains(&offset)
        })
    else {
        return Ok(None);
    };
    let Some(item) = name.syntax().parent() else {
        return Ok(None);
    };
    let batch = crate::tools::batch::in_definition_batch();
    let is_type = batch && (ast::Struct::can_cast(item.kind()) || ast::Enum::can_cast(item.kind()));
    if !is_type && !ast::Fn::can_cast(item.kind()) {
        return Ok(None);
    }
    if let Some(wanted) = expected {
        anyhow::ensure!(
            name.text().trim_start_matches("r#") == wanted,
            "stale Rust index: expected `{wanted}` at {}:{line}:{col}",
            path.display()
        );
    }
    // A free function (including a test) is its own definition. Associated
    // items and trait signatures still need the normal owner resolution.
    let free_function = ast::Fn::can_cast(item.kind())
        && item.parent().is_some_and(|scope| {
            ast::SourceFile::can_cast(scope.kind()) || ast::ItemList::can_cast(scope.kind())
        });
    let named_item = batch && expected.is_some() && (is_type || free_function);
    if !named_item && !concrete_method(&item) {
        return Ok(None);
    }
    Ok(Some(Declaration {
        text,
        range: item.text_range(),
    }))
}

fn concrete_method(item: &ra_ap_syntax::SyntaxNode) -> bool {
    ast::Fn::can_cast(item.kind())
        && item
            .parent()
            .and_then(ast::AssocItemList::cast)
            .and_then(|items| items.syntax().parent())
            .and_then(ast::Impl::cast)
            .is_some_and(|owner| owner.trait_().is_some())
}
