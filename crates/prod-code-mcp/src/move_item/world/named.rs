/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The items of a module.

use super::scopes::{MACRO, TYPE, VALUE, attributes, kinds};
use crate::move_item::rust_syntax::range;
use ra_ap_syntax::AstNode;
use ra_ap_syntax::ast::{self, HasName, StructKind};
use std::ops::Range;

/// An item in a module.
#[derive(Clone, Debug)]
pub(in crate::move_item) struct Named {
    pub name: String,
    pub kinds: u8,
    pub attributes: Vec<String>,
    pub visibility: Option<String>,
    /// From its attributes on, without comments above it.
    pub span: Range<usize>,
    /// A name alone in a pattern means it: a constant, or a struct without fields.
    pub is_constant: bool,
    pub is_module: bool,
    /// What `extern crate shop as other;` names: `shop`, or `self`.
    pub krate: Option<String>,
    /// The variants of an enum, with the kinds of their names.
    pub variants: Vec<(String, u8)>,
    /// The functions and constants of a trait, with their places.
    pub members: Vec<(String, usize)>,
}

impl Named {
    /// Whether it is a macro of `macro_rules!`, which is there for all that comes behind it.
    pub fn is_by_order(&self) -> bool {
        self.kinds == MACRO && self.visibility.is_none()
    }

    /// Whether it is a macro that `#[macro_export]` puts into the root of the crate.
    pub fn is_exported(&self) -> bool {
        self.kinds == MACRO && self.attributes.iter().any(|it| it.contains("macro_export"))
    }
}

pub(super) fn named(item: &ast::Item) -> Option<Named> {
    let node = item.syntax();
    let name = match item {
        // `extern crate alloc as a;`
        ast::Item::ExternCrate(it) => match it.rename() {
            Some(it) => it.name()?.syntax().text().to_string(),
            None => it.name_ref()?.syntax().text().to_string(),
        },
        _ => {
            let name = node.children().find_map(ast::Name::cast)?;
            name.syntax().text().to_string()
        }
    };
    let variants = match item {
        ast::Item::Enum(it) => it.variant_list(),
        _ => None,
    };
    let variants = variants.into_iter().flat_map(|it| it.variants());
    let variants = variants.filter_map(|it| {
        let kinds = match it.kind() {
            StructKind::Record(_) => TYPE,
            _ => TYPE | VALUE,
        };
        Some((it.name()?.syntax().text().to_string(), kinds))
    });
    let is_unit = |it: &ast::Struct| matches!(it.kind(), StructKind::Unit);
    let is_constant = match item {
        ast::Item::Const(_) | ast::Item::Static(_) => true,
        ast::Item::Struct(it) => is_unit(it),
        _ => false,
    };
    let members = match item {
        ast::Item::Trait(it) => it.assoc_item_list(),
        _ => None,
    };
    let members = members.into_iter().flat_map(|it| it.assoc_items());
    let members = members.filter_map(|it| {
        let name = match it {
            ast::AssocItem::Fn(it) => it.name(),
            ast::AssocItem::Const(it) => it.name(),
            _ => None,
        };
        let name = name?;
        Some((name.syntax().text().to_string(), range(name.syntax()).start))
    });
    let attributes = attributes(item);
    let mut kinds = kinds(item);
    // `#[proc_macro] pub fn sql(..)` is a macro for other crates.
    let mut names = attributes.iter().map(|it| super::inside::name_of(it));
    if names.any(|it| matches!(it, "proc_macro" | "proc_macro_attribute")) {
        kinds |= MACRO;
    }
    let own = range(node);
    let first = node.children().find_map(ast::Attr::cast);
    let visibility = node.children().find_map(ast::Visibility::cast);
    let start = first.map_or(own.start, |it| range(it.syntax()).start);
    Some(Named {
        name,
        kinds,
        attributes,
        visibility: visibility.map(|it| it.syntax().text().to_string()),
        span: start..own.end,
        is_constant,
        is_module: matches!(item, ast::Item::Module(_)),
        krate: match item {
            ast::Item::ExternCrate(it) => it.name_ref().map(|it| it.syntax().text().to_string()),
            _ => None,
        },
        variants: variants.collect(),
        members: members.collect(),
    })
}
