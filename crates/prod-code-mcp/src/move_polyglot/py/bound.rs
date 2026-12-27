/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! The names that Python code gives a value.

use std::collections::{BTreeMap, BTreeSet};

use super::read::{Node, Source, all, children, field, fields, targets};

/// The names that code gives a value, each with the places where.
#[derive(Default)]
pub(super) struct Bound<'t> {
    pub names: BTreeMap<&'t str, Vec<usize>>,
    /// Those that a function takes from outside, `global a`.
    outer: BTreeSet<&'t str>,
}

impl<'t> Bound<'t> {
    fn add(&mut self, source: &Source<'t>, node: Node<'t>) {
        let places = self.names.entry(source.text_of(node)).or_default();
        places.push(node.start_byte());
    }
}

/// The expressions with a scope of their own.
pub(super) const COMPREHENSIONS: [&str; 4] = [
    "list_comprehension",
    "set_comprehension",
    "dictionary_comprehension",
    "generator_expression",
];

/// The name that an entry of an import gets, `a` of `a.b` and `c` of `a.b as c`.
pub(super) fn local_of<'t>(entry: Node<'t>) -> Option<Node<'t>> {
    match entry.kind() {
        "aliased_import" => field(entry, "alias"),
        _ => children(entry).find(|it| it.kind() == "identifier"),
    }
}

/// The names that a pattern of a `case` gives a value, and those that it compares with.
pub(super) fn parts_of_pattern<'t>(pattern: Node<'t>) -> (Vec<Node<'t>>, Vec<Node<'t>>) {
    let (mut bound, mut used) = (Vec::new(), Vec::new());
    for node in all(pattern) {
        let parent = node.parent().map_or("", |it| it.kind());
        match (node.kind(), parent) {
            ("dotted_name", _) => {
                let parts: Vec<Node> = children(node).filter(|it| it.is_named()).collect();
                let is_value = parts.len() > 1 || parent == "class_pattern";
                let kind = if is_value { &mut used } else { &mut bound };
                kind.extend(parts.first());
            }
            ("identifier", "as_pattern" | "splat_pattern" | "as_pattern_target") => {
                bound.push(node);
            }
            _ => {}
        }
    }
    (bound, used)
}

/// The names that the code in `node` binds, without those in its functions and classes.
pub(super) fn bound<'t>(source: &Source<'t>, node: Node<'t>) -> Bound<'t> {
    let mut found = Bound::default();
    collect(source, node, false, &mut found);
    let Bound { names, outer } = &mut found;
    names.retain(|name, _| !outer.contains(name));
    found
}

fn collect<'t>(source: &Source<'t>, node: Node<'t>, is_inner: bool, found: &mut Bound<'t>) {
    let mut names = Vec::new();
    match node.kind() {
        "function_definition" | "class_definition" => {
            if let Some(name) = field(node, "name") {
                found.add(source, name);
            }
            return;
        }
        "lambda" => return,
        "global_statement" | "nonlocal_statement" => {
            let names = children(node).filter(|it| it.kind() == "identifier");
            found.outer.extend(names.map(|it| source.text_of(it)));
            return;
        }
        "import_statement" | "import_from_statement" | "future_import_statement" => {
            names.extend(fields(node, "name").into_iter().filter_map(local_of));
        }
        "assignment" | "augmented_assignment" | "for_statement" => {
            names.extend(field(node, "left").map(targets).unwrap_or_default());
        }
        "named_expression" => names.extend(field(node, "name")),
        "as_pattern" => names.extend(field(node, "alias").map(targets).unwrap_or_default()),
        "except_clause" => names.extend(field(node, "alias").map(targets).unwrap_or_default()),
        "case_pattern" => names = parts_of_pattern(node).0,
        "delete_statement" => names.extend(children(node).flat_map(targets)),
        "type_alias_statement" => {
            let left = field(node, "left").map(all).unwrap_or_default();
            names.extend(left.into_iter().find(|it| it.kind() == "identifier"));
        }
        _ => {}
    }
    for name in names {
        found.add(source, name);
    }
    let is_inner = is_inner || COMPREHENSIONS.contains(&node.kind());
    for child in children(node) {
        collect(source, child, is_inner, found);
    }
}
