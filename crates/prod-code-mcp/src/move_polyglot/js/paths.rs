/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What the code of an item says of its place among the files: relative paths, and the folder of the
//! file itself.

use std::ops::Range;

use oxc_ast::AstKind;
use oxc_ast::ast::{Argument, Expression, StringLiteral};
use oxc_semantic::NodeId;
use oxc_span::GetSpan;

use super::clause::text_of;
use super::files::is_relative;
use super::read::{Source, range};

/// The module in `import("./deep.js")` or `require("./deep.js")`, when `node` is such a call with a
/// name that is written out.
pub(super) fn loaded<'a>(node: &AstKind<'a>) -> Option<&'a StringLiteral<'a>> {
    match node {
        AstKind::ImportExpression(it) => match &it.source {
            Expression::StringLiteral(it) => Some(it),
            _ => None,
        },
        AstKind::CallExpression(it) => {
            let is_loader = match &it.callee {
                Expression::Identifier(it) => it.name == "require",
                // `require.resolve`, and the mocks of the test runners.
                Expression::StaticMemberExpression(it) => match &it.object {
                    Expression::Identifier(it) => {
                        ["require", "jest", "vi"].contains(&it.name.as_str())
                    }
                    _ => false,
                },
                _ => false,
            };
            match it.arguments.first() {
                Some(Argument::StringLiteral(it)) if is_loader => Some(it),
                _ => None,
            }
        }
        _ => None,
    }
}

/// `import.meta` in `import.meta.url`.
fn is_meta(it: &Expression) -> bool {
    matches!(it, Expression::ImportMeta(_))
}

/// The relative paths in `within` that go by the folder of the file, without what is around them.
pub(super) fn paths_in(source: &Source, within: &[Range<usize>]) -> Vec<Range<usize>> {
    let text = source.program.source_text;
    let nodes = source.semantic.nodes();
    let is_there = |span: &Range<usize>| within.iter().any(|it| it.contains(&span.start));
    let mut found = Vec::new();
    // `./pages/` of `./pages/${name}.js`, and `./pages/*.js` of `!./pages/*.js`.
    let mut add = |start: usize, path: &str| {
        let sign = path.len() - path.trim_start_matches('!').len();
        let path = &path[sign..];
        if is_relative(path) {
            found.push(start + sign..start + sign + path.len());
        }
    };
    let literal = |it: &StringLiteral| (range(it.span).start + 1, text_of(it));
    for node in nodes.iter().filter(|it| is_there(&range(it.kind().span()))) {
        let kind = node.kind();
        if goes_by_old(source, &kind, within) {
            continue;
        }
        if let Some(it) = loaded(&kind) {
            let (start, path) = literal(it);
            add(start, &path);
            continue;
        }
        let path = match &kind {
            AstKind::TSImportType(it) => {
                let (start, path) = literal(&it.source);
                add(start, &path);
                None
            }
            // `new URL("./data.txt", import.meta.url)`
            AstKind::NewExpression(it) => {
                let base = it.arguments.get(1).map(|it| range(it.span()));
                let is_here = base.is_some_and(|it| &text[it] == "import.meta.url");
                it.arguments.first().filter(|_| is_here)
            }
            AstKind::CallExpression(it) => match &it.callee {
                // `import.meta.glob("./pages/*.js")` and `import.meta.resolve("./a.js")`
                Expression::StaticMemberExpression(member) if is_meta(&member.object) => {
                    it.arguments.first()
                }
                _ => None,
            },
            // `import(`./pages/${name}.js`)`
            AstKind::ImportExpression(it) => {
                if let Expression::TemplateLiteral(it) = &it.source {
                    let first = it.quasis.first().map(|it| range(it.span));
                    let folder =
                        first.and_then(|it| Some((it.start, text[it].rsplit_once('/')?.0)));
                    folder.into_iter().for_each(|(at, path)| add(at, path));
                }
                None
            }
            // `@Component({ templateUrl: "./hero.html" })`
            AstKind::StringLiteral(it) => {
                let mut around = nodes.ancestor_kinds(node.id());
                if around.any(|it| matches!(it, AstKind::Decorator(_))) {
                    let (start, path) = literal(it);
                    add(start, &path);
                }
                None
            }
            _ => None,
        };
        match path {
            Some(Argument::StringLiteral(it)) => {
                let (start, path) = literal(it);
                add(start, &path);
            }
            Some(Argument::TemplateLiteral(it)) => {
                let first = it.quasis.first().map(|it| range(it.span));
                let folder = first.and_then(|it| Some((it.start, text[it].rsplit_once('/')?.0)));
                folder.into_iter().for_each(|(at, path)| add(at, path));
            }
            Some(Argument::ArrayExpression(it)) => {
                for it in it.elements.iter().filter_map(|it| it.as_expression()) {
                    if let Expression::StringLiteral(it) = it {
                        let (start, path) = literal(it);
                        add(start, &path);
                    }
                }
            }
            _ => {}
        }
    }
    found.extend(in_docs(source, within));
    found.sort_by_key(|it| (it.start, it.end));
    found.dedup();
    found
}

/// Whether `node` calls a `require` that the file has made for itself outside of `within`. That goes on
/// looking from the folder of the old file.
fn goes_by_old(source: &Source, node: &AstKind, within: &[Range<usize>]) -> bool {
    let AstKind::CallExpression(it) = node else {
        return false;
    };
    let called = match &it.callee {
        Expression::StaticMemberExpression(it) => &it.object,
        other => other,
    };
    let Expression::Identifier(it) = called else {
        return false;
    };
    let scoping = source.semantic.scoping();
    let reference = it.reference_id.get().map(|it| scoping.get_reference(it));
    let symbol = reference.and_then(|it| it.symbol_id());
    it.name == "require"
        && symbol.is_some_and(|it| {
            let at = range(scoping.symbol_span(it)).start;
            !within.iter().any(|it| it.contains(&at))
        })
}

/// Whether `createRequire(import.meta.url)`, the parent of the node `id`, is used only in ways that
/// hold in every folder: for a package, or as a `require` whose relative paths are changed.
fn is_for_packages(source: &Source, id: NodeId) -> bool {
    let nodes = source.semantic.nodes();
    let made = nodes.parent_id(id);
    let AstKind::CallExpression(it) = nodes.kind(made) else {
        return false;
    };
    let is_maker = match &it.callee {
        Expression::Identifier(it) => it.name == "createRequire",
        Expression::StaticMemberExpression(it) => it.property.name == "createRequire",
        _ => false,
    };
    is_maker
        && match nodes.parent_kind(made) {
            AstKind::CallExpression(it) => matches!(it.arguments.first(),
                Some(Argument::StringLiteral(it)) if !is_relative(&text_of(it))),
            AstKind::VariableDeclarator(it) => {
                let names = it.id.get_binding_identifiers();
                names.iter().all(|it| it.name == "require")
            }
            _ => false,
        }
}

/// `./types.js` of `@param {import("./types.js").Cart} cart`.
fn in_docs(source: &Source, within: &[Range<usize>]) -> Vec<Range<usize>> {
    let text = source.program.source_text;
    let comments = source.program.comments.iter().map(|it| range(it.span));
    let comments = comments.filter(|it| within.iter().any(|all| all.contains(&it.start)));
    let mut found = Vec::new();
    for comment in comments {
        let start = comment.start;
        for (at, word) in text[comment.clone()].match_indices("import(") {
            let at = start + at + word.len();
            let rest = &text[at..comment.end];
            let quote = rest.chars().next().filter(|it| matches!(it, '"' | '\''));
            let path = quote.and_then(|quote| rest[1..].split(quote).next());
            let path = path.filter(|it| is_relative(it) && !it.contains(['\n', ' ']));
            found.extend(path.map(|it| at + 1..at + 1 + it.len()));
        }
    }
    found
}

/// The first place in `within` where the code asks for the file or the folder that it is in, and does
/// more with it than naming a path.
pub(super) fn own_place(source: &Source, within: &[Range<usize>]) -> Option<(usize, String)> {
    let nodes = source.semantic.nodes();
    let text = source.program.source_text;
    let is_there = |span: &Range<usize>| within.iter().any(|it| it.contains(&span.start));
    let paths = paths_in(source, within);
    let mut places = nodes.iter().filter_map(|node| {
        let span = range(node.kind().span());
        let is_it = match node.kind() {
            AstKind::IdentifierReference(it) => {
                let reference = it.reference_id.get();
                let is_own = reference.is_some_and(|it| {
                    let reference = source.semantic.scoping().get_reference(it);
                    reference.symbol_id().is_some()
                });
                ["__dirname", "__filename"].contains(&it.name.as_str()) && !is_own
            }
            AstKind::StaticMemberExpression(it) => {
                let name = it.property.name.as_str();
                let is_one = ["dirname", "filename", "url"].contains(&name) && is_meta(&it.object);
                // The path in front of it is changed.
                let is_base = match nodes.parent_kind(node.id()) {
                    AstKind::NewExpression(it) => {
                        let first = it.arguments.first().map(|it| range(it.span()));
                        first.is_some_and(|it| paths.iter().any(|path| it.contains(&path.start)))
                    }
                    _ => false,
                };
                is_one && !is_base && !is_for_packages(source, node.id())
            }
            _ => false,
        };
        (is_it && is_there(&span)).then(|| (span.start, text[span].to_string()))
    });
    places.next()
}
