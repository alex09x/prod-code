/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Reading a JavaScript or TypeScript file, and what its statements declare.

use std::ops::Range;
use std::path::Path;

use oxc_allocator::Allocator;
use oxc_ast::ast::{Declaration, ExportDefaultDeclarationKind, Program, Statement};
use oxc_parser::Parser;
use oxc_semantic::{Semantic, SemanticBuilder};
use oxc_span::{SourceType, Span};

use super::clause::text_of;
use super::markup::code_of;

/// A place in a text, and what is wrong there.
pub(super) type Problem = (usize, String);

pub(super) struct Source<'a> {
    /// It is TypeScript.
    pub is_typed: bool,
    pub program: &'a Program<'a>,
    pub semantic: Semantic<'a>,
    pub problems: Vec<Problem>,
}

pub(super) fn range(span: Span) -> Range<usize> {
    span.start as usize..span.end as usize
}

/// What `with` makes of the `text` of `file`, or why that cannot be read.
pub(super) fn read<T>(
    text: &str,
    file: &Path,
    with: impl FnOnce(&Source) -> T,
) -> Result<T, Problem> {
    let own = SourceType::from_path(file).unwrap_or(SourceType::tsx());
    // Markup is common in files that are called `.js`, and so are the types of Flow.
    let kinds = match own.is_typescript() {
        true => vec![own],
        false => vec![own.with_jsx(true), SourceType::tsx()],
    };
    let code = code_of(text, file);
    let text = code.as_ref();
    let mut first = None;
    for (index, kind) in kinds.iter().enumerate() {
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, text, *kind).parse();
        let mut problems: Vec<Problem> = Vec::new();
        problems.extend(parsed.diagnostics.errors().map(|it| {
            (
                it.labels.first().map_or(0, |it| it.offset() as usize),
                it.message.to_string(),
            )
        }));
        if parsed.fatal_error || (!problems.is_empty() && index + 1 < kinds.len()) {
            first = first.or(problems.into_iter().next());
            continue;
        }
        let built = SemanticBuilder::new()
            .with_build_nodes(true)
            .with_check_syntax_error(true)
            .build(&parsed.program);
        problems.extend(built.diagnostics.errors().map(|it| {
            (
                it.labels.first().map_or(0, |it| it.offset() as usize),
                it.message.to_string(),
            )
        }));
        return Ok(with(&Source {
            is_typed: own.is_typescript(),
            program: &parsed.program,
            semantic: built.semantic,
            problems,
        }));
    }
    Err(first.unwrap_or_default())
}

/// The modules that a file imports or hands on, by its syntax alone, but for types.
pub(super) fn modules_in(text: &str, file: &Path) -> Vec<String> {
    let kind = SourceType::from_path(file).unwrap_or(SourceType::tsx());
    let kind = if kind.is_typescript() {
        kind
    } else {
        SourceType::tsx()
    };
    let (allocator, code) = (Allocator::default(), code_of(text, file));
    let parsed = Parser::new(&allocator, &code, kind).parse();
    let modules = parsed.program.body.iter().filter_map(|it| match it {
        Statement::ImportDeclaration(it) if !it.import_kind.is_type() => Some(&it.source),
        Statement::ExportFromDeclaration(it) if !it.export_kind.is_type() => Some(&it.source),
        Statement::ExportAllDeclaration(it) if !it.export_kind.is_type() => Some(&it.source),
        _ => None,
    });
    modules.map(text_of).collect()
}

/// The declaration in a statement, also in an `export`.
pub(super) fn declaration<'s, 'a>(statement: &'s Statement<'a>) -> Option<&'s Declaration<'a>> {
    match statement {
        Statement::ExportDeclaration(it) => Some(&it.declaration),
        _ => statement.as_declaration(),
    }
}

/// Whether the name at `at` in the `text` of `file` is that of something at its top.
pub(crate) fn is_at_top(text: &str, file: &Path, at: usize) -> bool {
    let is_there = |source: &Source| {
        let scoping = source.semantic.scoping();
        let root = scoping.root_scope_id();
        let mut own = scoping
            .symbol_ids()
            .filter(|id| scoping.symbol_scope_id(*id) == root);
        own.any(|id| {
            let again = scoping.symbol_redeclarations(id).iter().map(|it| it.span);
            let mut places = again.chain([scoping.symbol_span(id)]);
            places.any(|it| range(it).contains(&at))
        })
    };
    read(text, file, is_there).unwrap_or_default()
}

/// The names that a statement declares, with `default` for a default export without one.
pub(super) fn names_of(statement: &Statement) -> Vec<String> {
    if let Statement::ExportDefaultDeclaration(it) = statement {
        let id = match &it.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(it) => it.id.as_ref(),
            ExportDefaultDeclarationKind::ClassDeclaration(it) => it.id.as_ref(),
            ExportDefaultDeclarationKind::TSInterfaceDeclaration(it) => Some(&it.id),
            // `export default take;` is no declaration of it.
            _ if it
                .declaration
                .as_expression()
                .is_some_and(|it| it.is_identifier_reference()) =>
            {
                return Vec::new();
            }
            _ => None,
        };
        return vec![id.map_or("default".to_string(), |id| id.name.to_string())];
    }
    match declaration(statement) {
        Some(Declaration::VariableDeclaration(it)) => {
            let patterns = it.declarations.iter().map(|it| &it.id);
            let names = patterns.flat_map(|pattern| pattern.get_binding_identifiers());
            names.map(|id| id.name.to_string()).collect()
        }
        Some(other) => other.id().iter().map(|id| id.name.to_string()).collect(),
        None => Vec::new(),
    }
}

/// Whether a statement declares nothing that is left at run time.
pub(super) fn is_type(statement: &Statement) -> bool {
    match statement {
        Statement::ExportDefaultDeclaration(it) => {
            matches!(
                it.declaration,
                ExportDefaultDeclarationKind::TSInterfaceDeclaration(_)
            )
        }
        _ => declaration(statement).is_some_and(|it| it.is_type()),
    }
}

pub(super) fn is_function(statement: &Statement) -> bool {
    match statement {
        Statement::ExportDefaultDeclaration(it) => {
            let it = &it.declaration;
            matches!(it, ExportDefaultDeclarationKind::FunctionDeclaration(_))
        }
        _ => matches!(
            declaration(statement),
            Some(Declaration::FunctionDeclaration(_))
        ),
    }
}
