/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A file as others see it: what it declares, takes from other files and shows to them.

use std::collections::{BTreeMap, BTreeSet};

use oxc_ast::ast::Statement;

use super::clause::{Clause, clauses};
use super::loading::acts_at;
use super::read::{Problem, Source, is_function, is_type, names_of};
use super::steps::{Need, Step, emitted, steps, values};

/// What a file declares, imports and exports.
#[derive(Default)]
pub(super) struct Module {
    pub clauses: Vec<Clause>,
    /// It has an `import` or an `export`.
    pub is_module: bool,
    /// What it shows cannot be told, as with `module.exports` or `export =`.
    pub is_open: bool,
    /// The names that it shows itself, and whether only as a type.
    pub shown: BTreeMap<String, bool>,
    /// The names that its top declares, and whether only as a type.
    pub declared: BTreeMap<String, bool>,
    /// The names that it uses and neither declares nor imports.
    pub unknown: BTreeSet<String>,
    /// The names of its functions, which others can call before its code has run.
    pub ready: BTreeSet<String>,
    /// What it does while it loads.
    pub steps: Vec<Step>,
    /// What runs when something calls one of its functions.
    pub bodies: BTreeMap<String, Vec<Need>>,
    /// Where its code first does something while it loads, and does not only declare something.
    pub acts_at: Option<usize>,
    /// The imports that its code assigns to.
    pub written: BTreeSet<String>,
    pub problems: Vec<Problem>,
}

const COMMON_JS: [&str; 3] = ["module", "exports", "require"];

impl Module {
    pub fn of(source: &Source) -> Self {
        Self::with(source, false)
    }

    /// The same for a compiler that writes the types of a class with decorators into the code.
    pub fn with(source: &Source, has_metadata: bool) -> Self {
        let scoping = source.semantic.scoping();
        let steps = steps(source, has_metadata);
        let mut module = Module {
            clauses: clauses(source.program),
            problems: source.problems.clone(),
            steps: steps.steps,
            bodies: steps.bodies,
            acts_at: acts_at(source),
            ..Module::default()
        };
        for statement in &source.program.body {
            module.is_module |= statement.is_module_declaration();
            module.is_open |= matches!(statement, Statement::TSExportAssignment(_));
            let is_type = is_type(statement);
            if is_function(statement) {
                module.ready.extend(names_of(statement));
                if let Statement::ExportDefaultDeclaration(_) = statement {
                    module.ready.insert("default".to_string());
                }
            }
            for name in names_of(statement) {
                match statement {
                    Statement::ExportDeclaration(_) => {
                        *module.shown.entry(name.clone()).or_insert(true) &= is_type;
                    }
                    Statement::ExportDefaultDeclaration(_) => {
                        module.shown.insert("default".to_string(), is_type);
                    }
                    _ => {}
                }
                *module.declared.entry(name).or_insert(true) &= is_type;
            }
            if let Statement::ExportDefaultDeclaration(_) = statement {
                module.shown.entry("default".to_string()).or_insert(false);
            }
        }
        let unknown = scoping.root_unresolved_references().keys();
        module.unknown = unknown.map(|name| name.to_string()).collect();
        for clause in module.clauses.iter().filter(|it| it.is_export) {
            for entry in &clause.entries {
                let of_a_type = clause.source.is_none()
                    && module
                        .declared
                        .get(&entry.name)
                        .is_some_and(|is_type| *is_type);
                let is_type = clause.is_type || entry.is_type || of_a_type;
                module.shown.insert(entry.other.clone(), is_type);
            }
            if let Some(name) = &clause.namespace {
                let name = &source.program.source_text[name.clone()];
                module.shown.insert(name.to_string(), clause.is_type);
            }
        }
        module.is_open |=
            !module.is_module && COMMON_JS.iter().any(|name| module.unknown.contains(*name));
        for symbol in scoping
            .symbol_ids()
            .filter(|id| scoping.symbol_flags(*id).is_import())
        {
            if scoping
                .get_resolved_references(symbol)
                .any(|it| it.is_write())
            {
                module
                    .written
                    .insert(scoping.symbol_name(symbol).to_string());
            }
        }
        module
    }

    /// Whether what it shows as `name` is its own.
    pub fn is_own(&self, name: &str) -> bool {
        let lists = self.clauses.iter().filter(|it| it.is_export);
        let entries = lists.flat_map(|list| list.entries.iter().map(move |it| (list, it)));
        let mut listed = entries.filter(|(_, it)| it.other == name);
        match listed.next() {
            Some((list, it)) => list.source.is_none() && self.declared.contains_key(&it.name),
            None => self.declared.contains_key(name),
        }
    }

    /// The local names of the imports.
    pub fn imported(&self, text: &str) -> BTreeSet<String> {
        let imports = self.clauses.iter().filter(|it| !it.is_export);
        let mut names = BTreeSet::new();
        for import in imports {
            names.extend(import.locals(text).map(String::from));
        }
        names
    }
}

/// The modules that are loaded before the code of a file runs.
pub(super) fn loads_of(source: &Source, has_metadata: bool) -> Vec<String> {
    let emitted = has_metadata.then(|| emitted(source));
    let emitted = emitted.unwrap_or_default();
    let is_emitted = |it: &Clause| {
        let mut names = it.locals(source.program.source_text);
        !it.is_type && names.any(|name| emitted.iter().any(|(it, _)| it == name))
    };
    let clauses = clauses(source.program).into_iter();
    let clauses = clauses.filter(|it| it.source.is_some());
    let clauses = clauses.filter(|it| is_loaded(source, it) || is_emitted(it));
    clauses.map(|it| it.module).collect()
}

/// Whether the module of `clause` is loaded when the code runs. The compiler leaves out an import of
/// types.
fn is_loaded(source: &Source, clause: &Clause) -> bool {
    if clause.is_type || clause.is_export || !source.program.source_type.is_typescript() {
        return !clause.is_type;
    }
    let mut names = clause.locals(source.program.source_text).peekable();
    let scoping = source.semantic.scoping();
    names.peek().is_none()
        || names.any(|name| {
            let symbol = scoping.get_root_binding(name.into());
            symbol.is_some_and(|it| values(source, it).next().is_some())
        })
}
