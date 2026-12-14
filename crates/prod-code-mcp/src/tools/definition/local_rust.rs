/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A cursor on an impl method declaration already identifies the concrete
//! method. A second definition request can redirect it to the trait.

use crate::tools::symbols::sources::{byte_at_utf16, find_identifier_on_line};
use anyhow::Result;
use ra_ap_syntax::{AstNode, Edition, SourceFile, ast};
use std::path::Path;

pub(super) fn concrete_method(
    root: &Path,
    path: &Path,
    line: u32,
    col: u32,
    symbol: Option<&str>,
) -> Result<bool> {
    if path.extension().is_none_or(|e| e != "rs") || !path.starts_with(root) {
        return Ok(false);
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(false);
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
        return Ok(false);
    };
    let Some(column) = byte_at_utf16(row, col.saturating_sub(1)) else {
        return Ok(false);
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
        return Ok(false);
    };
    let Some(function) = name.syntax().parent().and_then(ast::Fn::cast) else {
        return Ok(false);
    };
    if let Some(wanted) = expected {
        anyhow::ensure!(
            name.text().trim_start_matches("r#") == wanted,
            "stale Rust index: expected `{wanted}` at {}:{line}:{col}",
            path.display()
        );
    }
    Ok(function
        .syntax()
        .parent()
        .and_then(ast::AssocItemList::cast)
        .and_then(|items| items.syntax().parent())
        .and_then(ast::Impl::cast)
        .is_some_and(|owner| owner.trait_().is_some()))
}
