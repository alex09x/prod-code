/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The imports and re-exports of a file.

use std::ops::Range;

use oxc_ast::ast::{
    ImportDeclarationSpecifier, ImportOrExportKind, ModuleExportName, Program, Statement,
    StringLiteral, WithClause,
};
use oxc_span::{GetSpan, Span};

use super::read::range;

/// `take`, `take as pull` or `type take` in the braces of an import or export.
pub(super) struct Entry {
    pub span: Range<usize>,
    /// The name that it has in the other module, or that a list gives to what the file declares.
    pub name: String,
    /// The name that it gets.
    pub other: String,
    pub is_type: bool,
}

/// `import a, { b, c as d } from "./m";`, `export { b } from "./m";`, `export * from "./m";`, or
/// `export { a };` without a module.
pub(super) struct Clause {
    pub span: Range<usize>,
    /// The module with its quotes.
    pub source: Option<Range<usize>>,
    pub module: String,
    pub is_export: bool,
    pub is_type: bool,
    /// `a`, which has the default export.
    pub default: Option<Range<usize>>,
    pub entries: Vec<Entry>,
    /// `export *`.
    pub is_star: bool,
    /// `* as a`.
    pub namespace: Option<Range<usize>>,
    /// `with { type: "json" }`.
    pub attributes: Option<Range<usize>>,
}

impl Clause {
    /// Whether it is only there for what the module does: `import "./style.css";`.
    pub fn is_silent(&self) -> bool {
        self.default.is_none() && self.namespace.is_none() && self.entries.is_empty()
    }

    /// The names that an import brings into the `text`.
    pub fn locals<'c>(&'c self, text: &'c str) -> impl Iterator<Item = &'c str> {
        let whole = self.default.iter().chain(&self.namespace);
        let whole = whole.map(|span| local_name(&text[span.clone()]));
        self.entries.iter().map(|it| it.other.as_str()).chain(whole)
    }
}

pub(super) fn text_of(literal: &StringLiteral) -> String {
    literal.value.as_str().unwrap_or_default().to_string()
}

fn exported_name(name: &ModuleExportName) -> String {
    match name {
        ModuleExportName::IdentifierName(it) => it.name.to_string(),
        ModuleExportName::IdentifierReference(it) => it.name.to_string(),
        ModuleExportName::StringLiteral(it) => text_of(it),
    }
}

/// The imports and re-exports of a file, in their order.
pub(super) fn clauses(program: &Program) -> Vec<Clause> {
    let is_type = |kind: ImportOrExportKind| kind == ImportOrExportKind::Type;
    let clause = |span: Span, source: Option<&StringLiteral>, with: Option<&WithClause>| Clause {
        span: range(span),
        source: source.map(|it| range(it.span)),
        module: source.map(text_of).unwrap_or_default(),
        is_export: true,
        is_type: false,
        default: None,
        entries: Vec::new(),
        is_star: false,
        namespace: None,
        // The word `with` is no part of its own place.
        attributes: with
            .zip(source)
            .map(|(it, source)| range(source.span).end..range(it.span).end),
    };
    let mut found = Vec::new();
    for statement in &program.body {
        found.push(match statement {
            Statement::ImportDeclaration(it) => {
                let mut import = clause(it.span, Some(&it.source), it.with_clause.as_deref());
                (import.is_export, import.is_type) = (false, is_type(it.import_kind));
                for specifier in it.specifiers.iter().flatten() {
                    match specifier {
                        ImportDeclarationSpecifier::ImportSpecifier(it) => {
                            import.entries.push(Entry {
                                span: range(it.span),
                                name: exported_name(&it.imported),
                                other: it.local.name.to_string(),
                                is_type: is_type(it.import_kind),
                            });
                        }
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(it) => {
                            import.default = Some(range(it.span));
                        }
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(it) => {
                            import.namespace = Some(range(it.span));
                        }
                    }
                }
                import
            }
            Statement::ExportFromDeclaration(it) => {
                let mut export = clause(it.span, Some(&it.source), it.with_clause.as_deref());
                export.is_type = is_type(it.export_kind);
                export.entries = it.specifiers.iter().map(exported).collect();
                export
            }
            Statement::ExportNamedDeclaration(it) => {
                let mut export = clause(it.span, None, None);
                export.is_type = is_type(it.export_kind);
                export.entries = it.specifiers.iter().map(exported).collect();
                export
            }
            Statement::ExportAllDeclaration(it) => {
                let mut export = clause(it.span, Some(&it.source), it.with_clause.as_deref());
                export.is_type = is_type(it.export_kind);
                match &it.exported {
                    Some(name) => {
                        export.namespace = Some(range(name.span()));
                    }
                    None => export.is_star = true,
                }
                export
            }
            _ => continue,
        });
    }
    found
}

fn exported(it: &oxc_ast::ast::ExportSpecifier) -> Entry {
    Entry {
        span: range(it.span),
        name: exported_name(&it.local),
        other: exported_name(&it.exported),
        is_type: it.export_kind == ImportOrExportKind::Type,
    }
}

/// `a` of `a` and of `* as a`.
pub(super) fn local_name(specifier: &str) -> &str {
    specifier.split_whitespace().last().unwrap_or(specifier)
}
