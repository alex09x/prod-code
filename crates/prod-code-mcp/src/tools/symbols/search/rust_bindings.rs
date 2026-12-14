/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::{Path, SymbolHit, read_name_scan_text};
use ra_ap_syntax::{
    AstNode, SourceFile,
    ast::{self, HasName},
};

/// Prefer a crate-relative match to a longer suffix, e.g. b::name over
/// nested::b::name. Two nested matches with the same suffix remain ambiguous.
pub(crate) fn owner_bonus(root: &Path, hit: &SymbolHit, qualifiers: &[&str]) -> i32 {
    if hit.path.extension().is_none_or(|ext| ext != "rs") {
        return 0;
    }
    let Some((krate, path)) = hit.container.as_deref().and_then(|s| s.split_once("::")) else {
        return 0;
    };
    if path.split("::").eq(qualifiers.iter().copied())
        && super::super::matching::module_root_alias(root, &hit.path, krate)
    {
        1
    } else {
        0
    }
}

/// A let or parameter inside an impl belongs to its function. Keep it available
/// for bare-name queries and for suggestions, never as a field of the impl.
pub(super) fn in_functions(file: &Path, name: &str) -> Vec<SymbolHit> {
    let Some(text) = read_name_scan_text(file) else {
        return Vec::new();
    };
    if !text.contains(name) {
        return Vec::new();
    }
    let parsed = SourceFile::parse(&text, crate::move_item::rust_syntax::edition(file));
    let mut suggestions = Vec::new();
    let mut hits: Vec<_> = parsed
        .syntax_node()
        .descendants()
        .filter_map(ast::IdentPat::cast)
        .filter_map(|binding| {
            let ident = binding.name()?;
            if ident.text() != name {
                return None;
            }
            let function = binding.syntax().ancestors().find_map(ast::Fn::cast)?;
            let method = function.name()?;
            let owner = function
                .syntax()
                .ancestors()
                .find_map(ast::Impl::cast)
                .and_then(|imp| imp.self_ty());
            let container = if let Some(ty) = owner {
                // Offer the enclosing method as the closest real declaration.
                let start = usize::from(method.syntax().text_range().start());
                let (line, col) = crate::signature::position_at(&text, start).ok()?;
                suggestions.push(SymbolHit {
                    path: file.to_path_buf(),
                    name: method.text().to_string(),
                    kind: "Method",
                    container: Some(ty.to_string()),
                    line,
                    col,
                });
                format!("{ty}::{method}")
            } else {
                method.text().to_string()
            };
            let offset = usize::from(ident.syntax().text_range().start());
            let (line, col) = crate::signature::position_at(&text, offset).ok()?;
            Some(SymbolHit {
                path: file.to_path_buf(),
                name: name.to_string(),
                kind: "Variable",
                container: Some(container),
                line,
                col,
            })
        })
        .collect();
    hits.extend(suggestions);
    hits
}
