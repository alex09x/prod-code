/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Reading a Python file: its statements, and where its names stand.

use std::collections::BTreeSet;
use std::ops::Range;

pub(super) use tree_sitter::Node;
use tree_sitter::Parser;

pub(super) struct Source<'t> {
    pub text: &'t str,
    pub root: Node<'t>,
}

/// What `with` makes of `text`. A part that is no Python is left out of the tree, and the rest is
/// there all the same.
pub(super) fn read<T>(text: &str, with: impl FnOnce(&Source) -> T) -> T {
    let mut parser = Parser::new();
    let language = tree_sitter_python::LANGUAGE.into();
    parser
        .set_language(&language)
        .expect("the grammar is made for this parser");
    let tree = parser
        .parse(text, None)
        .expect("nothing stops the parser before the end");
    with(&Source {
        text,
        root: tree.root_node(),
    })
}

impl<'t> Source<'t> {
    pub fn text_of(&self, node: Node<'t>) -> &'t str {
        &self.text[node.byte_range()]
    }
}

pub(super) fn children(node: Node) -> impl Iterator<Item = Node> {
    (0..node.child_count()).filter_map(move |index| node.child(index))
}

pub(super) fn field<'t>(node: Node<'t>, name: &str) -> Option<Node<'t>> {
    node.child_by_field_name(name)
}

/// The nodes with one of the field's names, `a` and `b as c` of an import.
pub(super) fn fields<'t>(node: Node<'t>, name: &str) -> Vec<Node<'t>> {
    let mut cursor = node.walk();
    node.children_by_field_name(name, &mut cursor).collect()
}

/// `node` and everything in it, in the order of the text.
pub(super) fn all(node: Node) -> Vec<Node> {
    let mut found = Vec::new();
    let mut next = vec![node];
    while let Some(node) = next.pop() {
        found.push(node);
        let mut inside: Vec<Node> = children(node).collect();
        inside.reverse();
        next.extend(inside);
    }
    found
}

/// The nodes around `node`, the nearest first.
pub(super) fn around(node: Node) -> impl Iterator<Item = Node> {
    std::iter::successors(node.parent(), |it| it.parent())
}

/// The statements in `node`, a module or a block, without comments.
pub(super) fn statements(node: Node) -> Vec<Node> {
    let inside = children(node).filter(|it| it.is_named() && it.kind() != "comment");
    inside.collect()
}

/// The function or the class that `statement` declares, below its decorators.
pub(super) fn declared(statement: Node) -> Option<Node> {
    let inside = match statement.kind() {
        "decorated_definition" => field(statement, "definition")?,
        _ => statement,
    };
    let is_one = matches!(inside.kind(), "function_definition" | "class_definition");
    is_one.then_some(inside)
}

/// The names in the targets of an assignment, a loop or a `with`: `a` and `b` of `a, (b, c.d)`.
pub(super) fn targets(node: Node) -> Vec<Node> {
    match node.kind() {
        "identifier" => vec![node],
        "attribute" | "subscript" => Vec::new(),
        _ => children(node).flat_map(targets).collect(),
    }
}

/// The text in the quotes of a string without anything else in it.
pub(super) fn string_text<'t>(source: &Source<'t>, node: Node<'t>) -> Option<&'t str> {
    let inside: Vec<Node> = children(node).collect();
    let is_plain = |it: &Node| matches!(it.kind(), "string_start" | "string_end");
    match inside.as_slice() {
        [start, content, end] if node.kind() == "string" && is_plain(start) && is_plain(end) => {
            let is_text = !source.text_of(*start).contains(['b', 'B', 'f', 'F']);
            let content = Some(*content).filter(|it| it.kind() == "string_content" && is_text);
            content.map(|it| source.text_of(it))
        }
        _ => None,
    }
}

/// The names anywhere in `node` that are no attributes: `a` of `a.b`.
pub(super) fn names<'t>(source: &Source<'t>, node: Node<'t>) -> BTreeSet<&'t str> {
    let nodes = all(node).into_iter().filter(|it| it.kind() == "identifier");
    let nodes = nodes.filter(|it| {
        let parent = it.parent();
        let is_part = parent.is_some_and(|parent| {
            let is = |kind: &str, name: &str| {
                parent.kind() == kind && field(parent, name).is_some_and(|part| part == *it)
            };
            is("attribute", "attribute") || is("keyword_argument", "name")
        });
        !is_part
    });
    nodes.map(|it| source.text_of(it)).collect()
}

/// Where the names of an import's list are, or the whole of a node.
pub(super) fn span(node: Node) -> Range<usize> {
    node.byte_range()
}
