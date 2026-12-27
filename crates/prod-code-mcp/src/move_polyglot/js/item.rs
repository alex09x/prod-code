/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! The declaration that moves: its lines, how others get it, and what it needs.

use std::collections::BTreeSet;
use std::ops::Range;

use anyhow::{Result, ensure};
use oxc_ast::AstKind;
use oxc_ast::ast::{AssignmentTarget, Expression, Statement};
use oxc_span::GetSpan;

use super::clause::clauses;
use super::docs::names_in_docs;
use super::paths::{own_place, paths_in};
use super::place::with_comments;
use super::read::{Source, declaration, is_function, is_type, names_of, range};
use super::steps::values;
use crate::move_polyglot::edits::{line_end, line_start, next_line};

pub(super) struct Item {
    /// The name that it has in its file, or `default` when it has none.
    pub name: String,
    /// Its lines, with the comments right above it.
    pub lines: Range<usize>,
    /// The lines of statements that stand apart and set it up: `Card.Header = CardHeader;`.
    pub parts: Vec<Range<usize>>,
    /// The name that others import, when its own statement exports it.
    pub export: Option<String>,
    /// It is in a list, `export { take };`.
    pub is_listed: bool,
    /// Nothing of it is left at run time.
    pub is_type: bool,
    /// It is there before the code of its file runs.
    pub is_function: bool,
    /// Where an `export` belongs that it does not have.
    pub unexported: Vec<usize>,
    /// It contains markup.
    pub has_markup: bool,
    /// The names of its file that it uses.
    pub needs: BTreeSet<String>,
    /// Those of them that it uses only as types.
    pub typed: BTreeSet<String>,
    /// Those of them that only its comments name.
    pub documented: BTreeSet<String>,
    /// The names that it uses and its file does not have.
    pub unknown: BTreeSet<String>,
    /// The places of relative paths in it, `import("./deep.js")`, without their quotes.
    pub paths: Vec<Range<usize>>,
    /// Where it asks for the place of its file, and how: `__dirname`.
    pub own_place: Option<(usize, String)>,
}

impl Item {
    /// What others name it in the braces of an import, when they can.
    pub fn exported(&self) -> Option<&str> {
        let listed = self.is_listed.then_some(self.name.as_str());
        self.export.as_deref().or(listed)
    }

    pub fn is_default(&self) -> bool {
        self.export.as_deref() == Some("default")
    }

    /// Whether `at` in the old file goes along.
    pub fn has(&self, at: usize) -> bool {
        let mut parts = [&self.lines].into_iter().chain(&self.parts);
        parts.any(|it| it.contains(&at))
    }
}

/// Where `statement` starts, with its decorators.
pub(super) fn starts_at(statement: &Statement) -> usize {
    let start = range(statement.span()).start;
    decorators(statement)
        .first()
        .map_or(start, |it| start.min(it.start))
}

fn decorators(statement: &Statement) -> Vec<Range<usize>> {
    use oxc_ast::ast::{Declaration, ExportDefaultDeclarationKind};
    let class = match statement {
        Statement::ExportDefaultDeclaration(it) => match &it.declaration {
            ExportDefaultDeclarationKind::ClassDeclaration(it) => Some(it),
            _ => None,
        },
        _ => match declaration(statement) {
            Some(Declaration::ClassDeclaration(it)) => Some(it),
            _ => None,
        },
    };
    let decorators = class.into_iter().flat_map(|it| it.decorators.iter());
    decorators.map(|it| range(it.span)).collect()
}

/// Whether `statement` only sets up what is called `name`: `Button.displayName = "Button";`.
pub(super) fn sets_up(statement: &Statement, name: &str) -> bool {
    let Statement::ExpressionStatement(it) = statement else {
        return false;
    };
    let Expression::AssignmentExpression(it) = &it.expression else {
        return false;
    };
    let mut target = match &it.left {
        AssignmentTarget::StaticMemberExpression(it) => &it.object,
        AssignmentTarget::ComputedMemberExpression(it) => &it.object,
        _ => return false,
    };
    while let Expression::StaticMemberExpression(it) = target {
        target = &it.object;
    }
    target.is_specific_id(name)
}

/// Where an `export` goes for `statement`: behind its decorators.
pub(super) fn place_of_export(text: &str, statement: &Statement) -> usize {
    match decorators(statement).last() {
        Some(last) => {
            let blank = text[last.end..].len() - text[last.end..].trim_start().len();
            last.end + blank
        }
        None => range(statement.span()).start,
    }
}

/// The lines of the statements from `first` to `last`, with the comments above them, when no other
/// code stands on them.
fn lines_of(source: &Source, text: &str, first: usize, last: usize) -> Option<Range<usize>> {
    let body = &source.program.body;
    let (start, end) = (starts_at(&body[first]), range(body[last].span()).end);
    let above = first
        .checked_sub(1)
        .map_or(0, |it| range(body[it].span()).end);
    let below = body.get(last + 1).map_or(text.len(), starts_at);
    let mut top = with_comments(text, source.program, start, above);
    if first == 0 {
        // What is said about the file stays.
        top = super::place::below_header(text, source.program, top, start);
    }
    let lines = line_start(text, top)..next_line(text, end);
    let behind = text[end..line_end(text, end)].trim();
    let is_alone = text[lines.start..top].trim().is_empty()
        && above <= lines.start
        && below >= line_end(text, end)
        && (behind.is_empty() || behind.starts_with("//") || behind.starts_with("/*"));
    is_alone.then_some(lines)
}

/// The item that is declared at `at` in the `text` of the file called `file`.
pub(super) fn at(source: &Source, text: &str, at: usize, file: &str) -> Result<Item> {
    let body = &source.program.body;
    let line = |at: usize| text[..at].matches('\n').count() + 1;
    let around = body
        .iter()
        .position(|it| starts_at(it) <= at && at < range(it.span()).end);
    // A comment above it.
    let index = around.or_else(|| body.iter().position(|it| starts_at(it) >= at));
    let index = index.filter(|index| !names_of(&body[*index]).is_empty());
    let Some(index) = index else {
        anyhow::bail!(
            "nothing is declared at the top of {file} at line {}",
            line(at)
        );
    };
    let names = names_of(&body[index]);
    let nested = source.semantic.scoping();
    let nested = nested.symbol_ids().find(|id| {
        let is_here = range(nested.symbol_span(*id)).contains(&at);
        is_here && nested.symbol_scope_id(*id) != nested.root_scope_id()
    });
    if let Some(id) = nested {
        anyhow::bail!(
            "`{}` is inside `{}`, and a move takes what is at the top of a file",
            source.semantic.scoping().symbol_name(id),
            names[0]
        );
    }
    let name = names[0].clone();
    ensure!(
        names.len() == 1,
        "line {} of {file} declares {} together. Give each a declaration of its own first",
        line(range(body[index].span()).start),
        names.join(", ")
    );
    // Overloads, or a type beside the value of its name.
    let is_it = |index: usize| names_of(&body[index]) == [name.as_str()];
    let first = (0..index)
        .rev()
        .take_while(|index| is_it(*index))
        .last()
        .unwrap_or(index);
    let last = (index..body.len())
        .take_while(|index| is_it(*index) || sets_up(&body[*index], &name))
        .last()
        .unwrap_or(index);
    let more = (0..body.len())
        .find(|index| !(first..=last).contains(index) && names_of(&body[*index]).contains(&name));
    if let Some(more) = more {
        anyhow::bail!(
            "`{name}` is declared at line {} of {file} too. Put these declarations next to each other \
             first",
            line(starts_at(&body[more]))
        );
    }
    let Some(lines) = lines_of(source, text, first, last) else {
        anyhow::bail!("`{name}` shares a line of {file} with other code. Separate them first");
    };
    let is_apart = |it: &usize| !(first..=last).contains(it) && sets_up(&body[*it], &name);
    let parts = (0..body.len()).filter(is_apart);
    let parts: Vec<(usize, Range<usize>)> = parts
        .filter_map(|it| Some((it, lines_of(source, text, it, it)?)))
        .collect();
    let spans = |index: usize| starts_at(&body[index])..range(body[index].span()).end;
    let whole = spans(first).start..spans(last).end;
    let mut code = vec![whole];
    code.extend(parts.iter().map(|(it, _)| spans(*it)));
    let is_there = |at: usize| code.iter().any(|it| it.contains(&at));

    let group = &body[first..=last];
    let own_export = group.iter().find_map(|it| match it {
        Statement::ExportDeclaration(_) => Some(name.clone()),
        Statement::ExportDefaultDeclaration(_) => Some("default".to_string()),
        _ => None,
    });
    let is_listed = clauses(source.program).iter().any(|it| {
        let mut entries = it.entries.iter();
        it.source.is_none() && entries.any(|it| it.name == name && it.other == name)
    });
    let unexported = group.iter().filter(|it| {
        let is_exported = matches!(
            it,
            Statement::ExportDeclaration(_) | Statement::ExportDefaultDeclaration(_)
        );
        !is_exported && !names_of(it).is_empty()
    });
    let unexported = unexported.map(|it| place_of_export(text, it));
    let used = used_in(source, is_there, &name);
    let in_docs = |at: usize| lines.contains(&at) || is_there(at);
    let mut documented = names_in_docs(source, in_docs);
    let scoping = source.semantic.scoping();
    documented.retain(|it| {
        *it != name && !used.contains(it) && scoping.get_root_binding(it.as_str().into()).is_some()
    });
    let mut all = code.clone();
    all.push(lines.clone());
    Ok(Item {
        export: own_export,
        is_listed,
        is_type: group.iter().all(is_type),
        is_function: group.iter().any(is_function),
        unexported: unexported.collect(),
        has_markup: has_markup(source, is_there),
        typed: only_types(source, &code, &used),
        needs: used.union(&documented).cloned().collect(),
        documented,
        unknown: unknown_in(source, is_there),
        paths: paths_in(source, &all),
        own_place: own_place(source, &code),
        parts: parts.into_iter().map(|(_, it)| it).collect(),
        lines,
        name,
    })
}

/// The names of the top of the file that are used where `is_there` says so, but for `own`.
pub(super) fn used_in(
    source: &Source,
    is_there: impl Fn(usize) -> bool,
    own: &str,
) -> BTreeSet<String> {
    let scoping = source.semantic.scoping();
    let nodes = source.semantic.nodes();
    let of_top = scoping.symbol_ids().filter(|id| {
        scoping.symbol_scope_id(*id) == scoping.root_scope_id() && scoping.symbol_name(*id) != own
    });
    let used = of_top.filter(|id| {
        let mut places = scoping.get_resolved_references(*id);
        places.any(|it| is_there(range(nodes.kind(it.node_id()).span()).start))
    });
    used.map(|id| scoping.symbol_name(id).to_string()).collect()
}

/// The names there that nothing in the file declares: `window`.
fn unknown_in(source: &Source, is_there: impl Fn(usize) -> bool) -> BTreeSet<String> {
    let (scoping, nodes) = (source.semantic.scoping(), source.semantic.nodes());
    let unknown = scoping.root_unresolved_references().iter();
    let used = unknown.filter(|(_, ids)| {
        let mut places = ids.iter().map(|id| scoping.get_reference(*id).node_id());
        places.any(|it| is_there(range(nodes.kind(it).span()).start))
    });
    used.map(|(name, _)| name.to_string()).collect()
}

/// Those of `names` that stand `within` only for types. The settings of a compiler can make a value of
/// each type in a class with decorators.
fn only_types(
    source: &Source,
    within: &[Range<usize>],
    names: &BTreeSet<String>,
) -> BTreeSet<String> {
    let (scoping, nodes) = (source.semantic.scoping(), source.semantic.nodes());
    let is_there = |span: Range<usize>| within.iter().any(|it| it.contains(&span.start));
    let has_decorators = nodes
        .iter()
        .any(|it| matches!(it.kind(), AstKind::Decorator(_)) && is_there(range(it.kind().span())));
    let is_value = |name: &str| {
        let symbol = scoping.get_root_binding(name.into());
        symbol.is_some_and(|it| values(source, it).any(|id| is_there(range(nodes.kind(id).span()))))
    };
    let names = names.iter().filter(|it| !has_decorators && !is_value(it));
    names.cloned().collect()
}

/// Whether there is markup where `is_there` says so.
pub(super) fn has_markup(source: &Source, is_there: impl Fn(usize) -> bool) -> bool {
    source.semantic.nodes().iter().any(|node| {
        matches!(
            node.kind(),
            AstKind::JSXElement(_) | AstKind::JSXFragment(_)
        ) && is_there(range(node.kind().span()).start)
    })
}
