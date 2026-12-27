/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! The names that a module shows in its `__all__`.

use std::ops::Range;

use super::module::Module;
use super::read::{Node, Source, around, children, field, read, span, statements, string_text};
use super::steps::blocks_of;
use super::taking::take_statement;
use crate::move_polyglot::edits::Edits;
use crate::move_polyglot::entries::{beside, cuts};

/// One list of names in `__all__`.
#[derive(Clone, Debug)]
pub(super) struct NameList {
    /// What stands in it, with the names in the texts.
    pub entries: Vec<(Range<usize>, Option<String>)>,
    /// The bracket that ends it.
    pub end: Option<usize>,
    pub value: Range<usize>,
    /// It is a tuple, which needs a comma behind a single name.
    pub is_tuple: bool,
    /// The statement of `__all__ += [...]`, which can go as a whole.
    pub added_by: Option<Range<usize>>,
}

/// `__all__` of a module.
#[derive(Clone, Debug, Default)]
pub(super) struct Listed {
    pub lists: Vec<NameList>,
    /// There can be more names than these.
    pub is_open: bool,
}

impl Listed {
    pub fn names(&self) -> impl Iterator<Item = &str> {
        let entries = self.lists.iter().flat_map(|it| &it.entries);
        entries.filter_map(|(_, name)| name.as_deref())
    }

    pub fn has(&self, name: &str) -> bool {
        self.names().any(|it| it == name)
    }
}

/// The names in a value like `["a", "b"] + other.__all__`.
fn listed(source: &Source, value: Node, added_by: Option<&Range<usize>>, found: &mut Listed) {
    let list = |entries: Vec<Node>, end: Option<usize>, is_tuple: bool| NameList {
        entries: entries
            .into_iter()
            .map(|it| (span(it), string_text(source, it).map(String::from)))
            .collect(),
        end,
        value: span(value),
        is_tuple,
        added_by: added_by.cloned(),
    };
    match value.kind() {
        "list" | "tuple" | "set" => {
            let inside = children(value).filter(|it| it.is_named() && it.kind() != "comment");
            let last = children(value).last().filter(|it| !it.is_named());
            let end = last.map(|it| it.start_byte());
            let list = list(inside.collect(), end, value.kind() == "tuple");
            found.is_open |= list.entries.iter().any(|(_, name)| name.is_none());
            found.lists.push(list);
        }
        // `"a", "b"` without brackets.
        "expression_list" => {
            found.is_open = true;
            let names = children(value).filter(|it| string_text(source, *it).is_some());
            found.lists.push(list(names.collect(), None, true));
        }
        "string" => {
            found.is_open = true;
            found.lists.push(list(vec![value], None, false));
        }
        "binary_operator" => {
            found.is_open = true;
            for side in ["left", "right"].iter().filter_map(|it| field(value, it)) {
                listed(source, side, added_by, found);
            }
        }
        "parenthesized_expression" => {
            children(value)
                .filter(|it| it.is_named())
                .for_each(|it| listed(source, it, added_by, found));
        }
        // `sorted(["a", "b"])`
        "call" => {
            let name = field(value, "function").map_or("", |it| source.text_of(it));
            let arguments = field(value, "arguments").into_iter().flat_map(statements);
            let first = arguments.into_iter().next();
            match first.filter(|_| ["sorted", "list", "tuple", "set"].contains(&name)) {
                Some(first) => listed(source, first, added_by, found),
                None => found.is_open = true,
            }
        }
        _ => found.is_open = true,
    }
}

pub(super) fn list_of(source: &Source) -> Option<Listed> {
    let mut found: Option<Listed> = None;
    let mut next = vec![source.root];
    while let Some(block) = next.pop() {
        for statement in statements(block) {
            next.extend(blocks_of(statement));
            let assigned = children(statement).find(|it| {
                matches!(it.kind(), "assignment" | "augmented_assignment")
                    && field(*it, "left").is_some_and(|it| source.text_of(it) == "__all__")
            });
            let Some(assigned) = assigned else { continue };
            let whole = span(statement);
            let adds = assigned.kind() == "augmented_assignment";
            if let Some(value) = field(assigned, "right") {
                let found = found.get_or_insert_default();
                listed(source, value, adds.then_some(&whole), found);
            }
        }
    }
    found
}

/// `text` without the name in its `__all__`.
pub(super) fn without_shown(text: &str, name: &str) -> String {
    let Some(listed) = read(text, Module::of).listed else {
        return text.to_string();
    };
    let mut edits = Edits::default();
    for list in &listed.lists {
        let is_it = |it: &usize| list.entries[*it].1.as_deref() == Some(name);
        let gone: Vec<usize> = (0..list.entries.len()).filter(is_it).collect();
        if gone.is_empty() {
            continue;
        }
        let is_all = gone.len() == list.entries.len();
        if let Some(statement) = list.added_by.clone().filter(|_| is_all) {
            // `__all__ += ["take"]`
            read(text, |source| {
                let node = source
                    .root
                    .descendant_for_byte_range(statement.start, statement.end);
                let mut nodes = node
                    .into_iter()
                    .flat_map(|it| std::iter::once(it).chain(around(it)));
                if let Some(node) = nodes.find(|it| it.kind() == "expression_statement") {
                    take_statement(source, node, &mut edits);
                }
            });
            continue;
        }
        if is_all && list.end.is_none() {
            edits.replace(list.value.clone(), if list.is_tuple { "()" } else { "[]" });
            continue;
        }
        let spans: Vec<_> = list.entries.iter().map(|(it, _)| it.clone()).collect();
        for cut in cuts(text, &spans, &gone) {
            // `("take",)` has a comma of its own.
            let behind = &text[cut.end..];
            let rest = behind.trim_start().strip_prefix(',').filter(|_| is_all);
            let rest = rest.map(|it| it.trim_start_matches(' '));
            edits.cut(cut.start..rest.map_or(cut.end, |it| text.len() - it.len()));
        }
    }
    let mut out = edits.apply(text);
    // `("other")` is a text and no tuple.
    let again = read(&out, Module::of).listed.unwrap_or_default();
    let mut both = listed.lists.iter().zip(&again.lists);
    let open = both.find_map(
        |(was, is): (&NameList, &NameList)| match is.entries.as_slice() {
            [(only, _)] if is.end.is_none() && was.is_tuple => Some(only.end),
            _ => None,
        },
    );
    if let Some(at) = open {
        out.insert(at, ',');
    }
    out
}

/// `text` with the name in its `__all__`, when it has one.
pub(super) fn with_shown(text: &str, name: &str) -> String {
    let listed = read(text, Module::of).listed;
    let Some(listed) = listed.filter(|it: &Listed| !it.has(name)) else {
        return text.to_string();
    };
    let Some(list) = listed.lists.first() else {
        return text.to_string();
    };
    let mut edits = Edits::default();
    let mut texts = list.entries.iter().filter(|(_, name)| name.is_some());
    let quote = texts
        .next_back()
        .map_or("\"", |(it, _)| &text[it.end - 1..it.end]);
    let entry = format!("{quote}{name}{quote}");
    let spans: Vec<_> = list.entries.iter().map(|(it, _)| it.clone()).collect();
    match (spans.last(), list.end) {
        (Some(last), end) => {
            for (at, added) in beside(text, &spans, end.unwrap_or(last.end), &entry) {
                edits.replace(at..at, added);
            }
        }
        (None, Some(end)) => {
            let comma = if list.is_tuple { "," } else { "" };
            // An empty list over several lines gets a line for the name.
            let is_long = text[list.value.clone()].contains('\n');
            edits.replace(
                end..end,
                match is_long {
                    true => format!("    {entry},\n"),
                    false => format!("{entry}{comma}"),
                },
            );
        }
        (None, None) => {}
    }
    edits.apply(text)
}
