/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The uses of an item by its module, `a.take`, and by a text, `"shop.a.take"`.

use std::ops::Range;
use std::path::{Path, PathBuf};

use super::bound::bound;
use super::code::parameters;
use super::files::Files;
use super::module::{Import, Module, Place};
use super::read::{Node, Source, all, around, children, field, span, string_text};
use super::taking::node_of;
use super::view::View;

/// A use of the item as `a.take`, or as `setattr(a, "take", …)`.
pub(super) struct Member {
    /// The place of `a.take`, or of `a`.
    pub span: Range<usize>,
    pub is_by_text: bool,
    /// It gets a value there, or is deleted: `a.take = 1`.
    pub is_target: bool,
    /// The import that brings `a`, by its place in the list of them, and the entry there.
    pub import: usize,
    pub entry: usize,
}

/// The nearest function or class around `node`, when it is in one.
fn owner_of(node: Node) -> Option<Range<usize>> {
    let is_owner = |it: &Node| matches!(it.kind(), "function_definition" | "class_definition");
    around(node).find(is_owner).map(span)
}

/// Whether the function that `node` declares gives `name` a value itself.
fn has_own(source: &Source, node: Node, name: &str) -> bool {
    let is_function = node.kind() == "function_definition";
    let body = field(node, "body").filter(|_| is_function);
    let is_bound = body.is_some_and(|it| bound(source, it).names.contains_key(name));
    is_bound || (is_function && parameters(source, node).contains(&name))
}

/// Whether `node` gets a value: `a.take` in `a.take = 1` and `del a.take`.
fn is_target(node: Node) -> bool {
    let lists = [
        "pattern_list",
        "tuple_pattern",
        "list_pattern",
        "expression_list",
    ];
    let mut inner = node;
    for outer in around(node) {
        match outer.kind() {
            kind if lists.contains(&kind) => inner = outer,
            "assignment" | "augmented_assignment" | "for_statement" => {
                return field(outer, "left") == Some(inner);
            }
            "delete_statement" => return true,
            _ => return false,
        }
    }
    false
}

/// `a.b` of the nodes of `a.b.take`, without blanks. `None` for a call or an index.
fn dotted_text(source: &Source, node: Node) -> Option<String> {
    match node.kind() {
        "identifier" => Some(source.text[span(node)].to_string()),
        "attribute" => {
            let object = dotted_text(source, field(node, "object")?)?;
            let name = field(node, "attribute")?;
            Some(format!("{object}.{}", &source.text[span(name)]))
        }
        _ => None,
    }
}

/// The module that `text`, `a.b` in the code at `node` of `file`, is, with the import that brings it.
pub(super) fn module_at(
    (view, file, module): (&View, &Path, &Module),
    source: &Source,
    (node, text): (Node, &str),
) -> Option<(PathBuf, usize, usize)> {
    let mut parts = text.split('.').map(String::from);
    let first = parts.next()?;
    let parts: Vec<String> = parts.collect();
    let is_owner = |it: &Node| matches!(it.kind(), "function_definition" | "class_definition");
    let owners: Vec<Node> = around(node).filter(is_owner).collect();
    // The parameter of an inner function is not what one around it imports.
    let end = owners.iter().position(|it| has_own(source, *it, &first));
    let owners = owners.into_iter().take(end.map_or(usize::MAX, |it| it + 1));
    let owners: Vec<Range<usize>> = owners.map(span).collect();
    let owner = |import: &Import| node_of(source, import).and_then(owner_of);
    let imports = module.imports.iter().enumerate();
    let entries = imports.flat_map(|(index, import)| {
        let entries = import.entries.iter().enumerate();
        entries.map(move |(at, entry)| (index, import, at, entry))
    });
    let is_of_module = module
        .uses
        .iter()
        .any(|it| it.span.start == node.start_byte());
    let entries = entries.filter(|(_, import, _, entry)| {
        let is_here = match import.place {
            Place::Inside => owner(import).is_some_and(|it| owners.contains(&it)),
            _ => is_of_module,
        };
        entry.local == first && is_here
    });
    // The import of the nearest function counts, and `import a.b` and `import a.c` bind the same `a`.
    let mut entries: Vec<_> = entries.collect();
    entries.sort_by_key(|(_, import, ..)| {
        let own = owner(import).and_then(|it| owners.iter().position(|other| *other == it));
        own.unwrap_or(usize::MAX)
    });
    entries.into_iter().find_map(|(index, import, at, entry)| {
        let path = view.module_of(file, import, entry)?;
        let (path, count) = view.along(path, &parts);
        let found = view.files.at(&path).filter(|_| count == parts.len())?;
        Some((found.file()?.to_path_buf(), index, at))
    })
}

/// The first arguments of calls that have the text of `name` as the second one, `getattr(a, "take")`,
/// with the place of the text.
pub(super) fn by_text<'t>(source: &Source<'t>, name: &str) -> Vec<(Node<'t>, usize)> {
    let texts = all(source.root).into_iter();
    let texts = texts.filter(|it| string_text(source, *it) == Some(name));
    let pairs = texts.filter_map(|it| {
        let first = it.prev_named_sibling()?;
        let is_argument = it.parent()?.kind() == "argument_list";
        let is_name = matches!(first.kind(), "identifier" | "attribute");
        (is_argument && is_name).then(|| (first, it.start_byte()))
    });
    pairs.collect()
}

/// Whether `.take`, `:take` or `.take.run` behind a module names the item.
pub(super) fn names_item(rest: &str, name: &str) -> bool {
    let rest = rest.strip_prefix(['.', ':']);
    rest.is_some_and(|it| it.split(['.', ':']).next() == Some(name))
}

/// The end of the name of `old` at the start of `text` in `file`, 6 of `shop.a.take`.
pub(super) fn end_of_old(files: &Files, old: &Path, file: &Path, text: &str) -> Option<usize> {
    let ends = text.match_indices(['.', ':']).map(|(at, _)| at);
    let mut ends = ends.chain([text.len()]);
    ends.find(|end| files.file(file, &text[..*end]).as_deref() == Some(old))
}

/// The uses of what `old` has as `name` by the module itself.
pub(super) fn members(
    source: &Source,
    (view, file, module): (&View, &Path, &Module),
    (old, name): (&Path, &str),
) -> Vec<Member> {
    let nodes = all(source.root);
    let attributes = nodes.iter().filter(|it| it.kind() == "attribute");
    let attributes = attributes.filter_map(|it| {
        let is_it = field(*it, "attribute").is_some_and(|it| source.text[span(it)] == *name);
        let object = field(*it, "object").filter(|_| is_it)?;
        Some((
            span(*it),
            object,
            dotted_text(source, object)?,
            false,
            is_target(*it),
        ))
    });
    let texts = by_text(source, name).into_iter();
    let texts =
        texts.filter_map(|(it, _)| Some((span(it), it, dotted_text(source, it)?, true, false)));
    // `case events.Created(number=1):`
    let patterns = nodes.iter().filter(|it| {
        it.kind() == "dotted_name" && around(**it).any(|it| it.kind() == "case_pattern")
    });
    let patterns = patterns.filter_map(|it| {
        let parts: Vec<Node> = children(*it).filter(|it| it.is_named()).collect();
        let at = parts
            .iter()
            .skip(1)
            .position(|it| source.text[span(*it)] == *name)?
            + 1;
        let object = parts[..at]
            .iter()
            .map(|it| source.text[span(*it)].to_string());
        let object = object.collect::<Vec<_>>().join(".");
        let whole = it.start_byte()..parts[at].end_byte();
        Some((whole, parts[0], object, false, false))
    });
    let found = attributes.chain(texts).chain(patterns);
    let found = found.filter_map(|(whole, object, text, is_by_text, is_target)| {
        let first = std::iter::successors(Some(object), |it| field(*it, "object")).last()?;
        let (found, import, entry) = module_at((view, file, module), source, (first, &text))?;
        (found == old).then_some(Member {
            span: whole,
            is_by_text,
            is_target,
            import,
            entry,
        })
    });
    found
        .chain(in_quotes(source, (view, file, module), (old, name)))
        .collect()
}

/// `models.User` in the text of an annotation.
fn in_quotes(
    source: &Source,
    (view, file, module): (&View, &Path, &Module),
    (old, name): (&Path, &str),
) -> Vec<Member> {
    let quoted = module
        .uses
        .iter()
        .filter(|it| it.is_quoted && !it.parts.is_empty());
    let found = quoted.filter_map(|it| {
        let (path, count) = view.module_by(file, &it.name, &it.parts)?;
        let is_it = it.parts.get(count).is_some_and(|it| it == name)
            && view.files.at(&path)?.file() == Some(old);
        let whole = format!(
            "{}.{}",
            it.name,
            it.parts[..=count.min(it.parts.len() - 1)].join(".")
        );
        let end = it.span.start + whole.len();
        let is_there = source.text.get(it.span.start..end) == Some(whole.as_str());
        let imports = module.imports.iter().enumerate();
        let mut entries = imports
            .filter(|(_, it)| it.place != Place::Inside)
            .flat_map(|(at, import)| {
                let entries = import.entries.iter().enumerate();
                entries.map(move |(index, entry)| (at, index, entry))
            });
        let (import, entry, _) = entries.find(|(.., entry)| entry.local == it.name)?;
        (is_it && is_there).then_some(Member {
            span: it.span.start..end,
            is_by_text: false,
            is_target: false,
            import,
            entry,
        })
    });
    found.collect()
}
