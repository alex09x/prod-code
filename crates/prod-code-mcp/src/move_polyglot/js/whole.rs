/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The uses of an item that no import names: as `a.take` of `import * as a`, by `require` or by
//! `import()`.

use std::ops::Range;
use std::path::Path;

use oxc_ast::AstKind;
use oxc_ast::ast::{Argument, BindingPattern, Expression, PropertyKey, StringLiteral};
use oxc_semantic::NodeId;
use oxc_span::GetSpan;

use super::clause::{Clause, clauses, local_name, text_of};
use super::files::{Files, is_relative};
use super::paths::loaded;
use super::read::{Source, range};
use crate::parameter_object::Language;

#[derive(Default)]
pub(super) struct Uses {
    /// The places of `a.take`.
    pub members: Vec<Range<usize>>,
    /// Those that no rewriting follows, with what they are.
    pub others: Vec<(usize, String)>,
    /// Those that put something else in place of the file, `vi.mock("./a.js")`.
    pub mocks: Vec<(usize, String)>,
    /// How many times `a` is used at all.
    pub total: usize,
}

/// How a reference to the whole module uses it.
enum Part {
    /// `a.take`, with its place.
    Member(Range<usize>, String),
    /// Of these names, or of all when there are none.
    Some(Vec<String>),
    All,
}

fn part(source: &Source, id: NodeId) -> Part {
    let nodes = source.semantic.nodes();
    let node = range(nodes.kind(id).span());
    let member = |span, name: &str| Part::Member(range(span), name.to_string());
    match nodes.parent_kind(id) {
        AstKind::StaticMemberExpression(it) if range(it.object.span()) == node => {
            member(it.span, &it.property.name)
        }
        AstKind::TSQualifiedName(it) if range(it.left.span()) == node => {
            member(it.span, &it.right.name)
        }
        // `<a.take />` is another thing than `<take />`, but `<a.Take />` is not.
        AstKind::JSXMemberExpression(it) => {
            let name = it.property.name.as_str();
            let is_nested = matches!(
                nodes.parent_kind(nodes.parent_id(id)),
                AstKind::JSXMemberExpression(_)
            );
            match name.starts_with(char::is_uppercase) && !is_nested {
                true => member(it.span, name),
                false => Part::Some(vec![name.to_string()]),
            }
        }
        AstKind::ComputedMemberExpression(it) if range(it.object.span()) == node => {
            match &it.expression {
                Expression::StringLiteral(it) => Part::Some(vec![text_of(it)]),
                _ => Part::All,
            }
        }
        AstKind::VariableDeclarator(it) => match &it.id {
            BindingPattern::ObjectPattern(it) if it.rest.is_none() => {
                let keys = it.properties.iter().map(|it| match &it.key {
                    PropertyKey::StaticIdentifier(it) => Some(it.name.to_string()),
                    PropertyKey::StringLiteral(it) => Some(text_of(it)),
                    _ => None,
                });
                keys.collect::<Option<Vec<_>>>()
                    .map_or(Part::All, Part::Some)
            }
            _ => Part::All,
        },
        // The type of it. The compiler checks that.
        AstKind::TSTypeQuery(_) => Part::Some(Vec::new()),
        _ => Part::All,
    }
}

/// The functions that take a path as a title or print it.
const TITLES: [&str; 7] = [
    "describe", "it", "test", "suite", "context", "specify", "console",
];

/// `describe` of `describe.each(rows)`.
fn first_name<'e>(called: &'e Expression) -> Option<&'e str> {
    match called {
        Expression::Identifier(it) => Some(it.name.as_str()),
        Expression::StaticMemberExpression(it) => first_name(&it.object),
        Expression::CallExpression(it) => first_name(&it.callee),
        _ => None,
    }
}

/// The module that a call loads: `import("./a.js")`, or by a path what `createRequire` made or a test
/// puts another module in place of.
fn named<'a>(node: &AstKind<'a>) -> Option<&'a StringLiteral<'a>> {
    let by_path = || {
        let AstKind::CallExpression(it) = node else {
            return None;
        };
        let is_title = first_name(&it.callee).is_some_and(|it| TITLES.contains(&it));
        match it.arguments.first() {
            Some(Argument::StringLiteral(path)) if !is_title && is_relative(&text_of(path)) => {
                Some(&**path)
            }
            _ => None,
        }
    };
    loaded(node).or_else(by_path)
}

/// The uses in the file `from` of what `old` shows as `name`, without the ones that name it in an
/// import.
pub(super) fn uses(source: &Source, files: &Files, from: &Path, old: &Path, name: &str) -> Uses {
    let text = source.program.source_text;
    let mut uses = Uses::default();
    let leads = |module: &str| files.find_itself(from, module).as_deref() == Some(old);
    let scoping = source.semantic.scoping();
    let is_whole = |it: &&Clause| it.namespace.is_some() && leads(&it.module);
    for clause in clauses(source.program).iter().filter(is_whole) {
        let Some(span) = clause.namespace.clone() else {
            continue;
        };
        if clause.is_export {
            let what = format!("others get it as `{}.{name}`", &text[span]);
            uses.others.push((clause.span.start, what));
            continue;
        }
        let local = local_name(&text[span]);
        let Some(symbol) = scoping.get_root_binding(local.into()) else {
            continue;
        };
        for reference in scoping.get_resolved_references(symbol) {
            uses.total += 1;
            let at = range(source.semantic.nodes().kind(reference.node_id()).span()).start;
            match part(source, reference.node_id()) {
                Part::Member(span, it) if it == name => uses.members.push(span),
                Part::Some(names) if names.iter().any(|it| it == name) => {
                    uses.others
                        .push((at, format!("it is taken from `{local}`")));
                }
                Part::All => uses
                    .others
                    .push((at, format!("`{local}` is used as a whole"))),
                _ => {}
            }
        }
    }
    let nodes = source.semantic.nodes().iter().map(|it| it.kind());
    // The compiler knows the type of an `import()`.
    let is_typed = Language::of(from) == Some(Language::TypeScript);
    let nodes = nodes.filter(|it| !(is_typed && matches!(it, AstKind::ImportExpression(_))));
    let has_name = || {
        let mut words = text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'));
        name == "default" || words.any(|word| word == name)
    };
    let has_name = has_name();
    for node in nodes {
        if !named(&node).is_some_and(|it| leads(&text_of(it))) {
            continue;
        }
        let at = range(node.span()).start;
        match arguments_of_mock(&node) {
            // Nothing of the real module is left then.
            Some(1) => {
                let what = "a mock takes the place of the whole file".to_string();
                uses.mocks.push((at, what));
            }
            Some(_) if has_name => {
                let what = "a mock takes the place of the file".to_string();
                uses.mocks.push((at, what));
            }
            None if has_name => uses
                .others
                .push((at, "it is loaded at run time".to_string())),
            _ => {}
        }
    }
    uses
}

/// How many arguments `vi.mock("./a.js", …)` has, when `node` is that. With one nothing says what
/// comes in place of the file.
fn arguments_of_mock(node: &AstKind) -> Option<usize> {
    let AstKind::CallExpression(it) = node else {
        return None;
    };
    let names = ["mock", "doMock", "setMock", "unstable_mockModule"];
    let is_mock = matches!(&it.callee, Expression::StaticMemberExpression(it)
        if names.contains(&it.property.name.as_str()));
    is_mock.then_some(it.arguments.len())
}
