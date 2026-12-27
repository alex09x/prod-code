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

/// Writes the restrictions in `text`, `pub(super)`, one module deeper. An inline module in it has its
/// own ones.
fn rebase(text: &str, edition: Edition) -> String {
    let source = super::rust_syntax::parse(text, edition);
    let mut out = text.to_string();
    let mut edits = Vec::new();
    for path in source.syntax().descendants().filter_map(ast::Path::cast) {
        if path.qualifier().is_some() || !super::rust_syntax::in_visibility(&path) {
            continue;
        }
        let Some(segment) = path.segment() else {
            continue;
        };
        let head = segment.syntax().text().to_string();
        let nested = path
            .syntax()
            .ancestors()
            .filter_map(ast::Module::cast)
            .filter(|m| {
                m.item_list().is_some_and(|items| {
                    super::rust_syntax::range(items.syntax())
                        .contains(&super::rust_syntax::range(segment.syntax()).start)
                })
            })
            .count();
        let mut chain = path.clone();
        let mut supers = usize::from(head == "super");
        while let Some(parent) = chain.syntax().parent().and_then(ast::Path::cast) {
            if parent
                .segment()
                .is_some_and(|s| s.syntax().text().to_string() == "super")
            {
                supers += 1;
                chain = parent;
            } else {
                break;
            }
        }
        // The selected item does not include its old surrounding module. A chain that
        // reaches that boundary (including from a local inline module) must grow too.
        if (head == "super" && supers >= nested) || (head == "self" && nested == 0) {
            let has_in = path
                .syntax()
                .ancestors()
                .find_map(ast::Visibility::cast)
                .is_some_and(|v| {
                    v.syntax()
                        .descendants_with_tokens()
                        .filter_map(|n| n.into_token())
                        .any(|t| t.text() == "in")
                });
            edits.push((
                super::rust_syntax::range(segment.syntax()),
                if head == "super" {
                    if has_in {
                        "super::super"
                    } else {
                        "in super::super"
                    }
                } else {
                    "super"
                },
            ));
        }
    }
    for (span, replacement) in edits.into_iter().rev() {
        out.replace_range(span, replacement);
    }
    out
}

/// `item` for a module below its own one: with what its visibility meant there, and open to the parent
/// when it was private.
pub(super) fn for_child(item: &str, edition: Edition) -> String {
    let item = rebase(item, edition);
    let own = super::visibility::with_visibility(&item, "pub(super)", edition);
    own.unwrap_or(item)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_move_widens_items_but_not_impls_or_macros() {
        let widened = |item: &str| for_child(item, Edition::CURRENT);
        assert_eq!(widened("fn f() {}"), "pub(super) fn f() {}");
        assert_eq!(
            widened("#[inline]\nfn f() {}"),
            "#[inline]\npub(super) fn f() {}"
        );
        assert_eq!(
            widened("pub(super) fn f() {}"),
            "pub(in super::super) fn f() {}"
        );
        assert_eq!(widened("pub(self) fn f() {}"), "pub(super) fn f() {}");
        for item in [
            "impl Foo { fn f() {} }",
            "unsafe impl Send for Foo {}",
            "macro_rules! m { () => {}; }",
        ] {
            assert_eq!(widened(item), item);
        }
    }
}
