/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The declaration that moves: its lines, and what it needs of its module.

use std::collections::BTreeMap;
use std::ops::Range;

use anyhow::{Result, ensure};

use super::bound::bound;
use super::module::Module;
use super::place::is_text;
use super::read::{Node, Source, all, children, declared, field, span, statements};
use crate::move_polyglot::edits::{line_end, line_start, next_line};

/// When code needs a name.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Need {
    /// In an annotation that Python does not look at.
    Types,
    Run,
}

pub(super) struct Item {
    pub name: String,
    /// Its lines, with its decorators and the comments right above it.
    pub lines: Range<usize>,
    /// It is a function or a class.
    pub is_block: bool,
    /// The names that it uses and does not have itself.
    pub needs: BTreeMap<String, Need>,
    /// It has annotations.
    pub is_typed: bool,
    /// The variables of its module that it gives a value, each with the place where it says so.
    pub globals: Vec<(String, usize)>,
}

/// Whether a comment at the top of a file is about the file and not about what comes next.
fn is_header(comment: &str) -> bool {
    let words = [
        "license",
        "licence",
        "copyright",
        "mypy:",
        "pyright:",
        "ruff:",
        "flake8:",
        "pylint:",
        "isort:",
        "fmt:",
    ];
    let small = comment.to_lowercase();
    words.iter().any(|word| small.contains(word))
}

/// `#!/usr/bin/env python` and `# coding: utf-8`, which hold in the first two lines only.
fn is_for_python(text: &str, comment: &Range<usize>) -> bool {
    let line = text[..comment.start].matches('\n').count();
    let words = ["#!", "coding:", "coding="];
    line < 2 && words.iter().any(|it| text[comment.clone()].contains(it))
}

/// Where the comments start that stand right above `at`. Those that say something about the file at
/// its top stay there, all of them.
pub(super) fn with_comments(source: &Source, at: usize) -> usize {
    let text = source.text;
    let comments = children(source.root).filter(|it| it.kind() == "comment");
    let comments: Vec<Range<usize>> = comments.map(span).filter(|it| it.end <= at).collect();
    let (mut start, mut is_of_file) = (at, false);
    for comment in comments.into_iter().rev() {
        let is_near = text[comment.end..start].matches('\n').count() == 1
            && text[comment.end..start].trim().is_empty();
        let is_alone = line_start(text, comment.start) == comment.start;
        if !is_near || !is_alone || is_for_python(text, &comment) {
            break;
        }
        is_of_file |= is_header(&text[comment.clone()]);
        start = comment.start;
    }
    let above = text[..start].lines().filter(|it| !it.trim().is_empty());
    let is_top = above.clone().count() < 3 && above.clone().all(|it| it.starts_with('#'));
    if is_of_file && is_top { at } else { start }
}

/// The names that a statement at the top of a module binds.
pub(super) fn names_of<'t>(source: &Source<'t>, statement: Node<'t>) -> Vec<&'t str> {
    if statement.kind().starts_with("import") || statement.kind() == "future_import_statement" {
        return Vec::new();
    }
    let mut names: Vec<_> = bound(source, statement).names.into_iter().collect();
    names.sort_by_key(|(_, places)| places[0]);
    names.into_iter().map(|(name, _)| name).collect()
}

/// Whether a statement only sets up what is called `name`: `take.short_description = "Takes"`.
pub(super) fn sets_up(source: &Source, statement: Node, name: &str) -> bool {
    let mut inside = children(statement);
    let assigned = inside.find(|it| it.kind().ends_with("assignment"));
    let mut target = assigned.and_then(|it| field(it, "left"));
    let mut is_part = false;
    while let Some(it) = target.filter(|it| it.kind() == "attribute") {
        is_part = true;
        target = field(it, "object");
    }
    let is_plain = statement.kind() == "expression_statement" && is_part;
    is_plain && target.is_some_and(|it| it.kind() == "identifier" && source.text_of(it) == name)
}

/// The item that is declared at `at` in the file called `file`.
pub(super) fn at(source: &Source, module: &Module, at: usize, file: &str) -> Result<Item> {
    let text = source.text;
    let line = |at: usize| text[..at].matches('\n').count() + 1;
    let body = statements(source.root);
    let on_line =
        |it: &&Node| line_start(text, it.start_byte()) <= at && at <= line_end(text, it.end_byte());
    let around = body
        .iter()
        .position(|it| (it.start_byte()..=it.end_byte()).contains(&at));
    let around = around.or_else(|| body.iter().position(|it| on_line(&it)));
    // A comment above it.
    let index = around.or_else(|| body.iter().position(|it| it.start_byte() >= at));
    let is_block = |it: &Node| declared(*it).is_some();
    let can_move = |it: &Node| {
        is_block(it) || matches!(it.kind(), "expression_statement" | "type_alias_statement")
    };
    let Some(index) = index.filter(|it| !names_of(source, body[*it]).is_empty()) else {
        anyhow::bail!(
            "nothing is declared at the top of {file} at line {}",
            line(at)
        );
    };
    let nodes = all(body[index]).into_iter().filter(|it| *it != body[index]);
    let nested = nodes
        .filter_map(declared)
        .filter_map(|it| field(it, "name"));
    let own = declared(body[index]).and_then(|it| field(it, "name"));
    let mut nested = nested.filter(|it| Some(*it) != own);
    if let Some(name) = nested.find(|it| (it.start_byte()..=it.end_byte()).contains(&at)) {
        anyhow::bail!(
            "`{}` is inside {}, and a move takes what is at the top of a file",
            source.text_of(name),
            own.map_or("another statement".to_string(), |it| format!(
                "`{}`",
                source.text_of(it)
            ))
        );
    }
    ensure!(
        can_move(&body[index]),
        "line {} of {file} is in a statement of several parts, and a move takes a whole declaration",
        line(at)
    );
    let names = names_of(source, body[index]);
    let name = names[0].to_string();
    ensure!(
        names.len() == 1,
        "line {} of {file} declares {} together. Give each a declaration of its own first",
        line(body[index].start_byte()),
        names.join(", ")
    );
    // Overloads of a function stand next to each other.
    let is_it = |index: &usize| names_of(source, body[*index]) == [name.as_str()];
    let first = (0..index).rev().take_while(is_it).last().unwrap_or(index);
    let last = (index..body.len())
        .take_while(|index| is_it(index) || sets_up(source, body[*index], &name))
        .last()
        .unwrap_or(index);
    // A text right below a constant describes it.
    let is_near = |next: &Node| {
        let between = &text[body[last].end_byte()..next.start_byte()];
        !is_block(&body[last]) && is_text(next) && between.matches('\n').count() == 1
    };
    let last = last + usize::from(body.get(last + 1).is_some_and(is_near));
    let more = bound(source, source.root)
        .names
        .remove(name.as_str())
        .unwrap_or_default();
    let within = body[first].start_byte()..body[last].end_byte();
    if let Some(more) = more.into_iter().find(|it| !within.contains(it)) {
        anyhow::bail!(
            "`{name}` gets a value at line {} of {file} too. Put these declarations next to each \
             other first",
            line(more)
        );
    }

    let (start, end) = (within.start, within.end);
    let lines = with_comments(source, start)..next_line(text, end);
    let behind = text[end..line_end(text, end)].trim();
    ensure!(
        line_start(text, start) == start && (behind.is_empty() || behind.starts_with('#')),
        "`{name}` shares a line of {file} with other code. Separate them first"
    );
    let mut needs: BTreeMap<String, Need> = BTreeMap::new();
    let uses = module
        .uses
        .iter()
        .filter(|it| lines.contains(&it.span.start) && it.name != name);
    for it in uses {
        let is_silent = it.is_type && (it.is_quoted || module.has_late_types);
        let need = needs.entry(it.name.clone()).or_insert(Need::Types);
        if !is_silent {
            *need = Need::Run;
        }
    }
    let nodes = body[first..=last].iter().flat_map(|it| all(*it));
    let globals = nodes.clone().filter(|it| it.kind() == "global_statement");
    let globals = globals.flat_map(children);
    let globals = globals.filter(|it| it.kind() == "identifier");
    let globals = globals.map(|it| (source.text_of(it).to_string(), it.start_byte()));
    Ok(Item {
        globals: globals.collect(),
        is_block: body[first..=last].iter().any(is_block),
        is_typed: nodes.into_iter().any(|it| it.kind() == "type"),
        lines,
        needs,
        name,
    })
}
