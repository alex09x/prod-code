/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! The old file without the item.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use oxc_ast::ast::Statement;
use oxc_span::GetSpan;

use super::clause::{Entry, clauses, local_name};
use super::docs::names_in_docs;
use super::files::is_relative;
use super::item::{has_markup, sets_up, used_in};
use super::module::Module;
use super::neighbours::with_shown;
use super::place::{lines_of_import, take_out, whole_lines, with_export, with_import};
use super::read::{Source, range, read};
use super::rewrite::{OF_MARKUP, Planner};
use super::view::View;
use crate::move_polyglot::edits::{Edits, newline, tidy};
use crate::move_polyglot::specifiers::extension;
use crate::parameter_object::Language;

impl Planner<'_> {
    /// The old file without the item, and with an import of it where it still has a use.
    pub fn old_file(&mut self, around: &[PathBuf], texts: &BTreeMap<PathBuf, String>) -> String {
        let (route, text) = (self.route, self.text);
        let (item, old) = (route.item, route.old);
        let mut left = self.rest();
        for name in &self.shown {
            left = with_shown(&left, old, name);
        }
        let module = read(&left, old, Module::of).unwrap_or_default();
        let is_named = || {
            let names = read(&left, old, |source| names_in_docs(source, |_| true));
            names.is_ok_and(|it| it.contains(&item.name)) && self.has_checks(old, text)
        };
        if module.unknown.contains(&item.name) || is_named() {
            let path = route
                .files
                .name(old, route.new, &self.way_of_writing(around), old);
            left = with_import(&left, old, &route.wanted(&path));
            let called = self.called(old);
            self.notes.push(format!(
                "{called}: imports `{}` from `{path}` now",
                item.name
            ));
        }
        self.tell_parts(&left);
        left = self.shown_by_package(left, around);
        let after = |left: &str| {
            let mut texts = texts.clone();
            texts.insert(old.to_path_buf(), left.to_string());
            View::after(self.before, texts)
        };
        let is_circle = after(&left).runs(route.new, old);
        if is_circle {
            left = default_by_name(&left, old, &item.name);
        }
        let after = after(&left);
        let is_taken = around.iter().any(|file| after.takes(file, old));
        if !self.silent.is_empty() && !is_taken {
            // The new file has these imports now.
            left.clear();
        }
        let is_module = read(&left, old, Module::of).is_ok_and(|it| it.is_module);
        // The compiler takes a file without an import and an export for no module.
        if !is_module && Language::of(old) == Some(Language::TypeScript) && is_taken {
            let newline = newline(text);
            let is_open = !left.is_empty() && !left.ends_with('\n');
            let gap = if is_open { newline } else { "" };
            left.push_str(&format!("{gap}export {{}};{newline}"));
        }
        left
    }

    /// The old file without the item and without what only that needed.
    fn rest(&self) -> String {
        let edits = read(self.text, self.route.old, |source| {
            self.without_item(source)
        });
        let edits = edits.unwrap_or_default().closed(self.text);
        tidy(self.text, edits.apply(self.text))
    }

    /// Finds out whether nothing stays in the old file but imports for what their modules do:
    /// `import "./App.css";`. They go along then.
    pub fn find_silent(&mut self) {
        let left = self.rest();
        let modules = read(&left, self.route.old, |source| {
            let clauses = clauses(source.program);
            let is_silent = clauses.iter().all(|it| !it.is_export && it.is_silent());
            let is_all = clauses.len() == source.program.body.len();
            let modules = clauses.into_iter().map(|it| it.module);
            modules.filter(|_| is_silent && is_all).collect::<Vec<_>>()
        });
        self.silent = modules.unwrap_or_default();
    }

    /// A statement that sets the item up and cannot go along.
    fn tell_parts(&mut self, left: &str) {
        let (item, old) = (self.route.item, self.route.old);
        let at = read(left, old, |source| {
            let mut body = source.program.body.iter();
            let part = body.find(|it| sets_up(it, &item.name))?;
            Some(range(part.span()).start)
        });
        if let Ok(Some(at)) = at {
            let place = crate::signature::position_at(left, at).unwrap_or_default();
            let called = self.called(old);
            self.notes.push(format!(
                "{called} still sets a part of `{}`, and {} alone does not have that ({called}:{}:{})",
                item.name,
                self.called(self.route.new),
                place.0,
                place.1
            ));
        }
    }

    /// `left` of the old file with an export of the item, when others have it by the name of a
    /// package. They cannot name the new file.
    fn shown_by_package(&mut self, left: String, around: &[PathBuf]) -> String {
        let (route, old) = (self.route, self.route.old);
        let Some(name) = route.item.exported() else {
            return left;
        };
        let from = self.called(old);
        let by = around.iter().find_map(|it| self.by_package(it, name));
        let Some(by) = by else {
            let names = route.files.names_of(old);
            if let Some(own) = names
                .first()
                .filter(|_| !route.files.packages.is_private(old))
            {
                self.notes.push(format!(
                    "{from} is what `{own}` shows to others, and no longer exports `{name}`"
                ));
            }
            return left;
        };
        let path = self.way_of_writing(around);
        let path = route.files.name(old, route.new, &path, old);
        self.notes.push(format!(
            "{from}: exports `{name}` from `{path}` for those who import `{by}`"
        ));
        with_export(&left, old, name, &path, route.item.is_type)
    }

    /// The name of a package by which `file` has what the old file exports as `name`.
    fn by_package(&self, file: &Path, name: &str) -> Option<String> {
        let files = self.route.files;
        let module = self.before.module(file);
        let clauses = module.as_ref().as_ref().map(|it| it.clauses.as_slice());
        let mut clauses = clauses.unwrap_or_default().iter();
        let clause = clauses.find(|it| {
            let has_name = it.entries.iter().any(|it| it.name == name)
                || (it.default.is_some() && name == "default")
                || it.namespace.is_some()
                || it.is_star;
            has_name
                && it.source.is_some()
                && files.find_itself(file, &it.module).is_none()
                && files.find(file, &it.module).as_deref() == Some(self.route.old)
        });
        clause.map(|it| it.module.clone())
    }

    fn without_item(&self, source: &Source) -> Edits {
        let (text, item) = (self.text, self.route.item);
        let is_outside = |at: usize| !item.has(at);
        let mut edits = Edits::default();
        for lines in [&item.lines].into_iter().chain(&item.parts) {
            edits.cut(lines.clone());
        }
        for (span, _) in self.along.iter().filter(|(_, is_alone)| *is_alone) {
            edits.cut(whole_lines(text, span.clone()));
        }
        let mut rest = used_in(source, is_outside, &item.name);
        rest.extend(names_in_docs(source, is_outside));
        let has_markup = has_markup(source, is_outside);
        // What only the item used goes with it.
        let is_gone = |name: &str| {
            let is_silent = OF_MARKUP.contains(&name);
            let was_used = item.needs.contains(name) || (item.has_markup && is_silent);
            was_used && !rest.contains(name) && !(is_silent && has_markup)
        };
        // The new file shows a default export by that name only, so that a list here stays.
        let is_listed =
            |it: &Entry| it.name == item.name && it.other == item.name && !item.is_default();
        for clause in &clauses(source.program) {
            if clause.is_export {
                if clause.source.is_none() && clause.entries.iter().any(is_listed) {
                    take_out(text, clause, is_listed, false, &mut edits);
                }
                continue;
            }
            let whole = clause.namespace.clone();
            if whole.is_some_and(|span| is_gone(local_name(&text[span]))) {
                edits.cut(lines_of_import(text, clause.span.clone()));
                continue;
            }
            let default = clause.default.clone();
            let is_default = default.is_some_and(|span| is_gone(&text[span]));
            let gone = |it: &Entry| is_gone(&it.other);
            if is_default || clause.entries.iter().any(gone) {
                take_out(text, clause, gone, is_default, &mut edits);
            }
        }
        edits
    }

    /// An import that shows how paths are written here: with an ending or without one.
    pub(super) fn way_of_writing(&self, around: &[PathBuf]) -> String {
        let route = self.route;
        let in_file = |file: &PathBuf| {
            let module = self.before.module(file);
            let module = module.as_ref().as_ref().ok()?;
            let is_script = |it: &&String| {
                let found = is_relative(it)
                    .then(|| route.files.find(file, it))
                    .flatten();
                found.is_some_and(|it| !extension(&it.to_string_lossy()).is_empty())
            };
            let mut names = module.clauses.iter().map(|it| &it.module);
            names.find(is_script).cloned()
        };
        let own = [route.old.to_path_buf(), route.new.to_path_buf()];
        let written = own.iter().chain(around).find_map(in_file);
        written.unwrap_or_else(|| format!("./a{}", route.files.usual_ending(route.old)))
    }
}

/// `text` with `export { take as default };` for `export default take;`. The one hands on the name,
/// and the other reads the item while the file loads.
fn default_by_name(text: &str, file: &Path, name: &str) -> String {
    let edits = read(text, file, |source| {
        let mut edits = Edits::default();
        for statement in &source.program.body {
            let Statement::ExportDefaultDeclaration(it) = statement else {
                continue;
            };
            let value = it.declaration.as_expression();
            if value.is_some_and(|it| it.is_specific_id(name)) {
                let span = range(it.span);
                let end = if text[span.clone()].ends_with(';') {
                    ";"
                } else {
                    ""
                };
                edits.replace(span, format!("export {{ {name} as default }}{end}"));
            }
        }
        edits
    });
    edits.map_or_else(|_| text.to_string(), |it| it.apply(text))
}
