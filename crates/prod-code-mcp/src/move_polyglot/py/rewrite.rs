/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The new texts of the files that a move changes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::files::{is_package, module_path};
use super::follow::{Route, follow};
use super::item::sets_up;
use super::members::end_of_old;
use super::module::{Module, Place};
use super::notes::imported_in;
use super::place::Wanted;
use super::read::{read, statements};
use super::taking::{take_entries, with_blanks};
use super::view::View;
use crate::move_polyglot::edits::{Edits, line_end, text_in};
use crate::move_polyglot::specifiers::display;

pub(super) struct Planner<'p> {
    pub root: &'p Path,
    pub route: &'p Route<'p>,
    pub before: &'p View<'p>,
    /// The old file, and what it has.
    pub text: &'p str,
    pub module: &'p Module,
    /// The files of the checkout.
    pub scripts: &'p [PathBuf],
    /// Those with a star in an import.
    pub with_stars: Vec<PathBuf>,
    /// Those with an import of the item by an absolute name, in the code or in a text.
    pub with_code: Vec<PathBuf>,
    /// Some code asks a class for those that are made of it, `Base.__subclasses__()`.
    pub has_subclasses: bool,
    /// The annotations of the item need quotes in the new file.
    pub has_quotes: bool,
    pub notes: Vec<String>,
    pub problems: Vec<String>,
}

impl Planner<'_> {
    pub fn called(&self, file: &Path) -> String {
        display(self.root, file)
    }

    /// Whether the old module has the item in its `__all__`.
    pub fn is_listed(&self) -> bool {
        let listed = self.module.listed.as_ref();
        listed.is_some_and(|it| it.has(&self.route.item.name))
    }

    /// The files that have the item from its old module or could have it. The new texts of those
    /// that can follow go to `texts`.
    pub fn around(
        &mut self,
        files: &[PathBuf],
        texts: &mut BTreeMap<PathBuf, String>,
    ) -> Vec<PathBuf> {
        let route = self.route;
        let is_other = |it: &&PathBuf| *it != route.old && *it != route.new;
        let names = self.names_of_old();
        let mut around = Vec::new();
        for file in files.iter().filter(is_other) {
            let Ok(text) = text_in(file) else {
                self.unread(file);
                continue;
            };
            if text.contains("import *") {
                self.with_stars.push(file.clone());
            }
            self.has_subclasses |= text.contains("__subclasses__()");
            if imported_in(&text, &names, &route.item.name).is_some() {
                self.with_code.push(file.clone());
            }
            if !(text.contains("import") || text.contains(&route.item.name)) {
                continue;
            }
            if !self.has_to_do(file, &text) {
                continue;
            }
            around.push(file.clone());
            if let Some((text, notes)) = follow(&text, file, route, self.before) {
                let called = self.called(file);
                let notes = notes.iter().map(|it| format!("{called}: {it}"));
                self.notes.extend(notes);
                texts.insert(file.clone(), text);
            }
        }
        around
    }

    /// A file that is no UTF-8, and has the words of an import of the item.
    fn unread(&mut self, file: &Path) {
        let bytes = std::fs::read(file).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        let stem = module_path(self.route.old);
        let stem = stem.file_name().unwrap_or_default().to_string_lossy();
        if text.contains(&self.route.item.name) && text.contains(&*stem) && text.contains("import")
        {
            let called = self.called(file);
            self.problems.push(format!(
                "{called} is not in UTF-8 and is not changed, and it can have `{}`",
                self.route.item.name
            ));
        }
    }

    /// Whether `file` imports something of the old module or the new one, or names them in a text.
    fn has_to_do(&self, file: &Path, text: &str) -> bool {
        let (route, files) = (self.route, self.route.files);
        let both = [route.old, route.new];
        // The parse is worth it only where the last name of one of them is.
        let has_word = both.iter().any(|it| {
            let path = module_path(it);
            let word = path.file_name().unwrap_or_default().to_string_lossy();
            text.contains(&*word) || is_package(it)
        });
        // A package can show the module by another name.
        if !has_word && !text.contains(&format!(".{}", route.item.name)) {
            return false;
        }
        let module = self.before.module(file);
        // `import shop` in a function, and `shop.a.take()` there.
        let entries = module.imports.iter().filter(|it| it.place == Place::Inside);
        let mut entries = entries.flat_map(|it| it.entries.iter().map(move |entry| (it, entry)));
        let goes_down = entries.any(|(import, entry)| {
            let path = self.before.module_of(file, import, entry);
            path.is_some_and(|path| both.iter().any(|it| module_path(it).starts_with(&path)))
        });
        // `import shop`, and `shop.a.take()` below.
        let goes_by = module.uses.iter().any(|it| {
            let found = self.before.module_by(file, &it.name, &it.parts);
            let found = found.filter(|_| !it.parts.is_empty());
            found.is_some_and(|(path, _)| both.iter().any(|it| module_path(it) == path))
        });
        // It can look for the names of others in a table.
        let is_lazy = module.own.contains_key("__getattr__") && text.contains(&route.item.name);
        if goes_by || goes_down || is_lazy {
            return true;
        }
        module.imports.iter().any(|import| {
            let written = [import.written.as_str()]
                .into_iter()
                .filter(|it| !it.is_empty());
            let plain = import.entries.iter().filter(|_| import.module.is_none());
            let mut names = written.chain(plain.map(|it| it.name.as_str()));
            let is_one = names.any(|it| {
                let file = files.file(file, it);
                file.is_some_and(|it| both.contains(&it.as_path()))
            });
            is_one
                || import.entries.iter().any(|entry| {
                    let path = self.before.module_of(file, import, entry);
                    path.is_some_and(|path| both.iter().any(|it| module_path(it) == path))
                })
        }) || module
            .texts
            .iter()
            .any(|it| end_of_old(files, route.old, file, &it.text).is_some())
    }

    /// The old file without the item, and with an import of it where it still has a use. With
    /// `is_type` that is for the type checker alone.
    pub fn old_file(&mut self, around: &[PathBuf], is_type: bool, is_noted: bool) -> String {
        let (route, item) = (self.route, self.route.item);
        let left = with_blanks(self.text, item.lines.clone());
        let left = format!("{}{}", &self.text[..left.start], &self.text[left.end..]);
        let left = super::lists::without_shown(&left, &item.name);
        let mut left = self.without_unused(left, around);
        let module = read(&left, Module::of);
        let is_used = module.uses.iter().any(|it| it.name == item.name);
        if !is_used && !route.is_kept && !is_noted {
            return left;
        }
        let path = self.path_from(route.old, &module_path(route.new), around);
        let wanted = Wanted {
            module: Some(&path),
            entry: &item.name,
            is_type,
            // Nothing in the code tells a linter why it is there.
            behind: if is_used { "" } else { "# noqa: F401" },
        };
        let called = self.called(route.old);
        let note = format!("{called}: {}", wanted.statement());
        if !self.notes.contains(&note) {
            self.notes.push(note);
        }
        let is_set_up = read(&left, |source| {
            let mut parts = statements(source.root).into_iter();
            parts.any(|it| sets_up(source, it, &item.name))
        });
        left = self.with_import(&left, &wanted);
        if is_set_up {
            let note = format!(
                "{called} still sets a part of `{}`, and {} alone does not have that",
                item.name,
                self.called(route.new),
            );
            if !self.notes.contains(&note) {
                self.notes.push(note);
            }
        }
        left
    }

    /// Whether all that the old module still does with the item is to name it in annotations.
    pub fn is_only_typed(&self) -> bool {
        let item = self.route.item;
        let uses = self.module.uses.iter();
        let mut uses =
            uses.filter(|it| it.name == item.name && !item.lines.contains(&it.span.start));
        uses.all(|it| it.is_type && (it.is_quoted || self.module.has_late_types))
    }

    /// `left` of the old file without the imports that only the item needed.
    fn without_unused(&mut self, left: String, around: &[PathBuf]) -> String {
        let old = self.route.old;
        // Others can have them from a package, and a star shows them to nobody here.
        if is_package(old) || self.module.is_open {
            return left;
        }
        let module = read(&left, Module::of);
        let is_used = |name: &str| {
            let is_listed = module
                .listed
                .as_ref()
                .is_some_and(|it| it.has(name) || it.is_open);
            is_listed || module.uses.iter().any(|it| it.name == name)
        };
        let gone = module.imports.iter().map(|import| {
            let end = line_end(&left, import.span.end);
            let is_marked = left[import.span.end.min(end)..end].contains("noqa");
            let is_top = matches!(import.place, Place::Top) && !is_marked;
            let entries = import.entries.iter().enumerate().filter(|(_, it)| {
                let is_plain = import.written != "__future__";
                is_top
                    && is_plain
                    && self.route.item.needs.contains_key(&it.local)
                    && !is_used(&it.local)
                    && !self.is_taken(&it.local, around)
            });
            entries.map(|(index, _)| index).collect::<Vec<_>>()
        });
        let gone: Vec<Vec<usize>> = gone.collect();
        let mut edits = Edits::default();
        read(&left, |source| {
            for (import, gone) in module.imports.iter().zip(&gone) {
                if !gone.is_empty() {
                    take_entries(source, import, |it| gone.contains(&it), &mut edits);
                }
            }
        });
        let out = edits.apply(&left);
        // The first statement can be gone, and the blank lines behind it start the file then.
        match left.starts_with(['\n', '\r']) {
            true => out,
            false => out.trim_start_matches(['\n', '\r']).to_string(),
        }
    }
}
