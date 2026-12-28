/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The names that each module in a Rust file has, and the ones that it takes and shows by imports.

pub(in crate::move_item) use super::named::Named;
pub(super) use super::named::named;
use super::path::{Path, parts};
use crate::move_item::rust_syntax::{Unwrapped, behind_comments, range, unwrapped};
use ra_ap_syntax::ast::{HasAttrs, HasName, HasVisibility, StructKind};
use ra_ap_syntax::{AstNode, Edition, SyntaxNode, ast};
use std::collections::BTreeMap;
use std::ops::Range;

/// The kinds of names. Those of different kinds can be the same: a module `take` and a function.
pub(in crate::move_item) const TYPE: u8 = 1;
pub(in crate::move_item) const VALUE: u8 = 2;
pub(in crate::move_item) const MACRO: u8 = 4;

/// The kinds of names that a declaration takes.
pub(in crate::move_item) fn kinds(item: &ast::Item) -> u8 {
    match item {
        ast::Item::Fn(_) | ast::Item::Const(_) | ast::Item::Static(_) => VALUE,
        ast::Item::Struct(it) => match it.kind() {
            StructKind::Record(_) => TYPE,
            _ => TYPE | VALUE,
        },
        ast::Item::Enum(_)
        | ast::Item::Union(_)
        | ast::Item::Trait(_)
        | ast::Item::TypeAlias(_)
        | ast::Item::Module(_)
        | ast::Item::ExternCrate(_) => TYPE,
        ast::Item::MacroRules(_) | ast::Item::MacroDef(_) => MACRO,
        _ => 0,
    }
}

/// `#[cfg(unix)]` and the other attributes in front of `item`, without comments.
pub(in crate::move_item) fn attributes(item: &impl HasAttrs) -> Vec<String> {
    let attributes = item.attrs();
    attributes
        .map(|it| it.syntax().text().to_string())
        .collect()
}

pub(in crate::move_item) fn is_condition(attribute: &str) -> bool {
    let inside = attribute.trim_start_matches(['#', '[', ' ']);
    inside.starts_with("cfg") && !inside.starts_with("cfg_attr")
}

/// Those of `attributes` that say for which builds something is.
pub(in crate::move_item) fn conditions(attributes: &[String]) -> impl Iterator<Item = &String> {
    attributes.iter().filter(|it| is_condition(it))
}

/// Whether one of `attributes` makes a test: `#[test]`, `#[tokio::test]`.
pub(in crate::move_item) fn is_test(attributes: &[String]) -> bool {
    attributes.iter().any(|it| {
        let name = super::inside::name_of(it);
        matches!(name.rsplit("::").next(), Some("test" | "bench"))
    })
}

/// A `use` of a star, or of one name.
#[derive(Clone, Debug)]
pub(in crate::move_item) struct Use {
    /// The module of the star, or the item.
    pub path: Path,
    /// The path as it is written, `super::a::take`.
    pub parts: Vec<String>,
    pub is_global: bool,
    /// The name that it gets here, `_` for one without. A star has none.
    pub local: Option<String>,
    /// That of the whole statement, from its attributes to the `;`, without comments above it.
    pub span: Range<usize>,
    /// The part of the statement that has only this one.
    pub leaf: Range<usize>,
    /// Where its visibility starts, or the word `use` when it has none.
    pub visibility_at: usize,
    /// Where the word `use` is.
    pub word: usize,
    pub attributes: Vec<String>,
    /// `pub`, or `pub(crate)`.
    pub visibility: Option<String>,
    /// The statement has nothing else.
    pub is_alone: bool,
}

impl Use {
    pub fn is_public(&self) -> bool {
        self.visibility.as_deref() == Some("pub")
    }
}

/// What a file has in one of its modules.
#[derive(Clone, Debug)]
pub(in crate::move_item) struct Scope {
    /// The path of the module from the crate on, without that.
    pub module: Vec<String>,
    /// The place of its body.
    pub span: Range<usize>,
    /// The conditions of the module and of those around it in the file.
    pub conditions: Vec<String>,
    pub uses: Vec<Use>,
    pub items: Vec<Named>,
    /// The words in what the macros among its items get, with the conditions of the call. One of them
    /// can be the name of an item.
    pub words: BTreeMap<String, Vec<String>>,
    /// The files of `include!("tags.rs")` among its items.
    pub included: Vec<String>,
    pub calls: Vec<Call>,
}

/// The call of a macro among the items of a module.
#[derive(Clone, Debug)]
pub(in crate::move_item) struct Call {
    pub parts: Vec<String>,
    pub is_global: bool,
    pub conditions: Vec<String>,
}

/// The modules in `text`, which is the source of `module`, that one first.
pub(in crate::move_item) fn scopes(text: &str, module: &[String], edition: Edition) -> Vec<Scope> {
    let view = unwrapped(text, edition);
    let mut found = Vec::new();
    collect(
        view.tree.syntax(),
        (module.to_vec(), Vec::new()),
        (&view, edition),
        &mut found,
    );
    found
}

fn collect(
    node: &SyntaxNode,
    (module, conditions): (Vec<String>, Vec<String>),
    (view, edition): (&Unwrapped, Edition),
    found: &mut Vec<Scope>,
) {
    let at = found.len();
    // `#![cfg(unix)]` in the module itself.
    let own = node.children().filter_map(ast::Attr::cast);
    let own = own.map(|it| it.syntax().text().to_string().replacen("#!", "#", 1));
    let own = own.filter(|it| is_condition(it));
    let conditions = [conditions, own.collect()].concat();
    found.push(Scope {
        module: module.clone(),
        span: range(node),
        conditions: conditions.clone(),
        uses: Vec::new(),
        items: Vec::new(),
        words: BTreeMap::new(),
        included: Vec::new(),
        calls: Vec::new(),
    });
    for item in node.children().filter_map(ast::Item::cast) {
        let around = view.conditions_at(behind_comments(item.syntax()));
        if let ast::Item::Use(import) = &item {
            let uses = uses(import, &module, edition).into_iter().map(|mut it| {
                it.attributes.extend(around.iter().cloned());
                it
            });
            found[at].uses.extend(uses);
            continue;
        }
        match &item {
            ast::Item::ExternBlock(it) => found[at].items.extend(super::inside::foreign(it)),
            // What it gets are items beside it.
            ast::Item::MacroCall(it) if view.is_open(it) => {}
            ast::Item::MacroCall(it) => {
                found[at].items.extend(super::inside::made(it));
                let own = self::attributes(it);
                let when: Vec<String> = self::conditions(&own).chain(&around).cloned().collect();
                for word in super::inside::words(it) {
                    let known = found[at].words.entry(word).or_insert_with(|| when.clone());
                    // Two calls for different builds are there for more than one of them.
                    if *known != when {
                        known.clear();
                    }
                }
                found[at].included.extend(super::inside::included(it));
                let called = it.path().map(|it| parts(&it));
                found[at]
                    .calls
                    .extend(called.map(|(parts, is_global)| Call {
                        parts,
                        is_global,
                        conditions: when,
                    }));
            }
            _ => {}
        }
        let Some(mut named) = named(&item) else {
            continue;
        };
        named.attributes.extend(around);
        let name = named.name.clone();
        let mut inside = conditions.clone();
        inside.extend(self::conditions(&named.attributes).cloned());
        let derive = super::inside::derive(&named);
        found[at].items.push(named);
        found[at].items.extend(derive);
        if let ast::Item::Module(it) = &item
            && let Some(items) = it.item_list()
        {
            let inner = [module.as_slice(), &[name]].concat();
            collect(items.syntax(), (inner, inside), (view, edition), found);
        }
    }
}

/// The part of an import that leads to one thing.
#[derive(Clone, Debug)]
pub(in crate::move_item) struct Leaf {
    pub parts: Vec<String>,
    pub is_global: bool,
    /// The name that it brings. A star has none.
    pub local: Option<String>,
    pub span: Range<usize>,
}

/// The parts of an import that lead to one thing each.
pub(in crate::move_item) fn leaves(tree: &ast::UseTree) -> Vec<Leaf> {
    let mut leaves = Vec::new();
    collect_leaves(tree, (&[], false), &mut leaves);
    leaves
}

fn uses(import: &ast::Use, within: &[String], edition: Edition) -> Vec<Use> {
    let (Some(tree), Some(word)) = (import.use_tree(), import.use_token()) else {
        return Vec::new();
    };
    let leaves = leaves(&tree);
    let is_alone = leaves.len() == 1;
    let first = import.attrs().next().map(|it| range(it.syntax()).start);
    let visibility = import.visibility();
    let word = usize::from(word.text_range().start());
    let visibility_at = visibility.as_ref().map(|it| range(it.syntax()).start);
    let visibility_at = visibility_at.unwrap_or(word);
    let leaves = leaves.into_iter().map(|it| Use {
        path: Path::new(&it.parts, it.is_global, within, edition),
        parts: it.parts,
        is_global: it.is_global,
        local: it.local,
        span: first.unwrap_or(visibility_at)..range(import.syntax()).end,
        leaf: it.span,
        visibility_at,
        word,
        attributes: attributes(import),
        visibility: visibility.as_ref().map(|it| it.syntax().text().to_string()),
        is_alone,
    });
    leaves.collect()
}

/// What `tree` leads to below the path `above`.
fn collect_leaves(
    tree: &ast::UseTree,
    (above, is_global): (&[String], bool),
    leaves: &mut Vec<Leaf>,
) {
    let (own, starts) = tree.path().map_or_else(Default::default, |it| parts(&it));
    let mut whole = [above, own.as_slice()].concat();
    // `use ::{a, b};` has the sign without a path.
    let is_sign = tree.path().is_none() && tree.coloncolon_token().is_some();
    let is_global = is_global || (above.is_empty() && (starts || is_sign));
    if let Some(list) = tree.use_tree_list() {
        for tree in list.use_trees() {
            collect_leaves(&tree, (&whole, is_global), leaves);
        }
        return;
    }
    let span = range(tree.syntax());
    if tree.star_token().is_some() {
        return leaves.push(Leaf {
            parts: whole,
            is_global,
            local: None,
            span,
        });
    }
    // `use a::{self}` is a use of `a`.
    if whole.len() > 1 && whole.last().is_some_and(|it| it == "self") {
        whole.pop();
    }
    let other = tree.rename().map(|it| {
        let name = it.name().map(|it| it.syntax().text().to_string());
        name.unwrap_or("_".to_string())
    });
    let local = other.or_else(|| whole.last().cloned());
    if local.is_some() {
        leaves.push(Leaf {
            parts: whole,
            is_global,
            local,
            span,
        });
    }
}

#[cfg(test)]
#[path = "scopes_tests.rs"]
mod tests;
