/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! The names in annotations, also in the texts of these: `x: "Basket | None"`.

use std::collections::BTreeSet;

use super::bound::local_of;
use super::read::{Node, Source, all, children, field, fields, read, string_text};
use super::scope::{Use, Walker, last_name, uses};

/// The types that are made of others, and can have a text for one of them: `Optional["Basket"]`.
pub(super) const MADE_OF_TYPES: [&str; 26] = [
    "Optional",
    "Union",
    "List",
    "Dict",
    "Set",
    "FrozenSet",
    "Tuple",
    "Type",
    "Callable",
    "Iterable",
    "Iterator",
    "Sequence",
    "Mapping",
    "MutableMapping",
    "DefaultDict",
    "Awaitable",
    "Coroutine",
    "ClassVar",
    "Annotated",
    "list",
    "dict",
    "set",
    "frozenset",
    "tuple",
    "type",
    "defaultdict",
];

impl<'t> Walker<'_, 't> {
    pub fn typed(&mut self, node: Node<'t>) {
        let was = std::mem::replace(&mut self.is_type, true);
        self.visit_children(node);
        self.is_type = was;
    }

    /// `Literal["text"]` has a text in it, and `Annotated[int, "a page"]` only one type.
    pub fn generic(&mut self, node: Node<'t>) {
        let inside: Vec<Node> = children(node).filter(|it| it.is_named()).collect();
        let name = inside.first().map_or("", |it| last_name(self.source, *it));
        let types = match name {
            "Literal" => 0,
            "Annotated" => 1,
            _ => return self.visit_children(node),
        };
        let mut inside = inside.into_iter();
        if let Some(first) = inside.next() {
            self.visit(first);
        }
        let given = inside.flat_map(|it| match it.kind() {
            "type_parameter" => children(it).filter(|it| it.is_named()).collect(),
            _ => vec![it],
        });
        for (index, it) in given.enumerate() {
            if index < types {
                self.visit(it);
                continue;
            }
            let was = (self.is_type, self.is_alias);
            (self.is_type, self.is_alias) = (false, false);
            match it.kind() {
                "type" => self.visit_children(it),
                _ => self.visit(it),
            }
            (self.is_type, self.is_alias) = was;
        }
    }

    /// `"Basket | None"` in an annotation.
    pub fn quoted(&mut self, node: Node<'t>) {
        let Some(text) = string_text(self.source, node) else {
            return;
        };
        let start = self.source.text[node.byte_range()].find(text).unwrap_or(0);
        let start = node.start_byte() + start;
        let inner = read(text, |source| {
            let is_one = !source.root.has_error() && source.root.named_child_count() == 1;
            if is_one { uses(source) } else { Vec::new() }
        });
        for it in inner {
            if !self.is_hidden(&it.name) {
                self.uses.push(Use {
                    span: start + it.span.start..start + it.span.end,
                    within: self.function,
                    is_type: true,
                    is_quoted: true,
                    is_called: false,
                    name: it.name,
                    parts: it.parts,
                });
            }
        }
    }
}

/// `t` and `cast` for `import typing as t` and `from typing import cast`.
pub(super) fn typing_in<'t>(source: &Source<'t>) -> BTreeSet<&'t str> {
    let is_it = |it: Node<'t>| ["typing", "typing_extensions"].contains(&source.text_of(it));
    let mut found = BTreeSet::new();
    for node in all(source.root) {
        let is_from = node.kind() == "import_from_statement";
        if !is_from && node.kind() != "import_statement" {
            continue;
        }
        let of_it = field(node, "module_name").is_some_and(is_it);
        for entry in fields(node, "name") {
            let whole = field(entry, "name").unwrap_or(entry);
            if of_it || (!is_from && is_it(whole)) {
                found.extend(local_of(entry).map(|it| source.text_of(it)));
            }
        }
    }
    found
}
