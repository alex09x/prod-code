/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Where the current text of a file declares a name, so that an indexed position can be told
//! from a mere mention of the name: a call inside another function, a comment or a string
//! (#2147). Rust is read from its syntax tree; other languages are read lexically.

use super::declared_at::declared_at;
use super::declared_kinds;
use super::sources::starts_use;
use std::path::Path;

/// What an occurrence of a name is. A plain use is not an occurrence at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Site {
    /// A declaration: an item, a field, a variant, or a form the declaration scan recognizes.
    Declaration,
    /// A local binding, a parameter or a generic parameter of that name.
    Binding,
    /// An import or a re-export of the name, which an index lists next to the definition.
    Import,
    /// Live code this reader cannot judge. An indexed position there is kept; no hit moves to it.
    Unjudged,
}

/// One occurrence of a name: its 0-based line, its byte offset in that line and what it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Occurrence {
    pub(super) line: usize,
    pub(super) at: usize,
    pub(super) site: Site,
    /// The name of the impl, trait, module or type a declaration is a member of, when the
    /// reader can tell (Rust only); `None` for a free item and where it cannot say.
    pub(super) owner: Option<String>,
    /// A declaration the parser read at the top of the file or inside a function body, with no
    /// impl, trait, module or type around it: known to have no owner, unlike `owner: None` on
    /// a site the reader could not place (Rust only).
    pub(super) free: bool,
    /// The symbol kinds a declaration there can carry (see [`super::declared_kinds`]); empty
    /// when its form does not say, and for every site that is not a declaration.
    pub(super) kinds: &'static [&'static str],
}

/// Every place `text`, the file at `path`, declares, binds or imports `name`, in source order.
pub(super) fn occurrences(text: &str, path: &Path, name: &str) -> Vec<Occurrence> {
    if path.extension().and_then(|e| e.to_str()) == Some("rs") {
        rust_occurrences(text, name)
    } else {
        super::name_sites_lexical::lexical_occurrences(text, path, name)
    }
}

/// Rust: an identifier is a declaration where the parser reads a name, and an import inside a
/// `use`. A path, a call or a field access is a reference; comments and literals hold no
/// identifier. Inside a macro call the parser sees only tokens, so the declaration scan decides.
fn rust_occurrences(text: &str, name: &str) -> Vec<Occurrence> {
    use ra_ap_syntax::{Edition, NodeOrToken, SourceFile, SyntaxKind};
    let name = name.trim_end_matches('!');
    let mut starts = vec![0usize];
    starts.extend(text.match_indices('\n').map(|(at, _)| at + 1));
    let rows: Vec<&str> = text.lines().collect();
    let mut found = Vec::new();
    for element in SourceFile::parse(text, Edition::CURRENT)
        .syntax_node()
        .descendants_with_tokens()
    {
        let NodeOrToken::Token(token) = element else {
            continue;
        };
        if token.kind() != SyntaxKind::IDENT || token.text() != name {
            continue;
        }
        let Some(parent) = token.parent() else {
            continue;
        };
        let offset = usize::from(token.text_range().start());
        let line = starts.partition_point(|start| *start <= offset) - 1;
        let at = offset - starts[line];
        let row = rows.get(line).copied().unwrap_or_default();
        let declared = || {
            row.get(..at)
                .is_some_and(|before| declared_at(row, name) == Some(before.chars().count()))
        };
        let imported = || {
            starts_use(row)
                || parent
                    .ancestors()
                    .any(|n| matches!(n.kind(), SyntaxKind::USE | SyntaxKind::EXTERN_CRATE))
        };
        // The item, field or pattern a parsed name belongs to.
        let owner = match parent.kind() {
            SyntaxKind::NAME => parent.parent().map(|owner| owner.kind()),
            _ => None,
        };
        let site = match parent.kind() {
            SyntaxKind::NAME => match owner {
                Some(SyntaxKind::IDENT_PAT | SyntaxKind::TYPE_PARAM | SyntaxKind::CONST_PARAM) => {
                    Some(Site::Binding)
                }
                Some(SyntaxKind::RENAME) => Some(Site::Import),
                _ => Some(Site::Declaration),
            },
            SyntaxKind::TOKEN_TREE => macro_site(&parent, declared()),
            // Inside a `use` tree only the name the tree introduces is an import; a path
            // segment (`use name::Other`), a renamed original or a glob prefix is not.
            SyntaxKind::NAME_REF if in_use_tree(&parent) => {
                introduced_by_use(&parent).then_some(Site::Import)
            }
            // A `use` the parser could not place (below an unclosed brace) is still a `use`.
            _ if imported() => Some(Site::Import),
            SyntaxKind::NAME_REF => None,
            // Where the parser gave up, the declaration scan reads the row.
            _ => declared().then_some(Site::Declaration),
        };
        let Some(site) = site else {
            continue;
        };
        // A parsed item says what it is; tokens the parser gave no structure are read by
        // the word before them, as the declaration scan read them.
        let kinds = match (site, owner) {
            (Site::Declaration, Some(owner)) => declared_kinds::of_rust_item(owner),
            (Site::Declaration, None) => {
                declared_kinds::after(row.get(..at).unwrap_or_default(), true)
            }
            _ => declared_kinds::ANY,
        };
        let parsed = matches!((site, owner), (Site::Declaration, Some(_)));
        let owner = if parsed {
            parent.parent().and_then(|item| member_of(&item))
        } else {
            None
        };
        let free = parsed && owner.is_none();
        found.push(Occurrence {
            line,
            at,
            site,
            kinds,
            owner,
            free,
        });
    }
    found
}

/// Whether the name reference `name_ref` is inside a `use` tree.
fn in_use_tree(name_ref: &ra_ap_syntax::SyntaxNode) -> bool {
    use ra_ap_syntax::SyntaxKind;
    name_ref
        .ancestors()
        .any(|n| n.kind() == SyntaxKind::USE_TREE)
}

/// Whether the `use` tree around `name_ref` makes it a name in scope: the last segment of a
/// path with no rename and no glob, or the last segment before a group that has `self`.
fn introduced_by_use(name_ref: &ra_ap_syntax::SyntaxNode) -> bool {
    use ra_ap_syntax::SyntaxKind;
    let Some(path) = name_ref
        .parent()
        .and_then(|segment| segment.parent())
        .filter(|n| n.kind() == SyntaxKind::PATH)
    else {
        return false;
    };
    let Some(tree) = path.parent().filter(|n| n.kind() == SyntaxKind::USE_TREE) else {
        return false;
    };
    if tree.children().any(|c| c.kind() == SyntaxKind::RENAME)
        || tree
            .children_with_tokens()
            .any(|e| e.kind() == SyntaxKind::STAR)
    {
        return false;
    }
    match tree
        .children()
        .find(|c| c.kind() == SyntaxKind::USE_TREE_LIST)
    {
        None => true,
        Some(list) => list.children().any(|member| {
            member.kind() == SyntaxKind::USE_TREE
                && !member.children().any(|c| c.kind() == SyntaxKind::RENAME)
                && member
                    .children()
                    .find(|c| c.kind() == SyntaxKind::PATH)
                    .is_some_and(|p| p.text() == "self")
        }),
    }
}

/// The name of the impl (its self type), trait, module, enum or struct the item `item` is a
/// member of; `None` for an item at the top of the file or inside a function body.
fn member_of(item: &ra_ap_syntax::SyntaxNode) -> Option<String> {
    use ra_ap_syntax::SyntaxKind;
    for node in item.ancestors().skip(1) {
        match node.kind() {
            SyntaxKind::FN | SyntaxKind::CLOSURE_EXPR | SyntaxKind::BLOCK_EXPR => return None,
            SyntaxKind::IMPL => {
                let self_type = node
                    .children()
                    .filter(|child| child.kind() == SyntaxKind::PATH_TYPE)
                    .last()?;
                let text = self_type.text().to_string();
                let head = text.split('<').next().unwrap_or_default();
                return head.rsplit("::").next().map(|n| n.trim().to_string());
            }
            SyntaxKind::TRAIT
            | SyntaxKind::MODULE
            | SyntaxKind::ENUM
            | SyntaxKind::STRUCT
            | SyntaxKind::UNION => {
                return node
                    .children()
                    .find(|child| child.kind() == SyntaxKind::NAME)
                    .map(|name| name.text().to_string());
            }
            _ => {}
        }
    }
    None
}

/// What a token inside the token tree `tree` can be. `declared` says the declaration scan reads
/// a declaration there (`const NAME`, `fn name`, `let name`). A macro called where items stand
/// can declare items in any form of its own; one called inside a body can at most bind a local.
/// The body of a macro's definition declares what the scan recognizes, and the tokens of an
/// attribute declare nothing.
fn macro_site(tree: &ra_ap_syntax::SyntaxNode, declared: bool) -> Option<Site> {
    use ra_ap_syntax::SyntaxKind;
    let owner = tree
        .ancestors()
        .find(|n| n.kind() != SyntaxKind::TOKEN_TREE)?;
    if matches!(
        owner.kind(),
        SyntaxKind::MACRO_RULES | SyntaxKind::MACRO_DEF
    ) {
        return declared.then_some(Site::Declaration);
    }
    let call = Some(owner).filter(|n| n.kind() == SyntaxKind::MACRO_CALL)?;
    let among_items = call.parent().is_some_and(|owner| {
        matches!(
            owner.kind(),
            SyntaxKind::SOURCE_FILE
                | SyntaxKind::ITEM_LIST
                | SyntaxKind::ASSOC_ITEM_LIST
                | SyntaxKind::EXTERN_ITEM_LIST
                | SyntaxKind::MACRO_ITEMS
        )
    });
    match (among_items, declared) {
        (true, true) => Some(Site::Declaration),
        (true, false) => Some(Site::Unjudged),
        (false, true) => Some(Site::Binding),
        (false, false) => None,
    }
}
