/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! The files that had the item by a star, `from .a import *`, and those that get another one by it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::files::{is_package, module_path};
use super::follow::show_again;
use super::lists::with_shown;
use super::loading::failures;
use super::members::end_of_old;
use super::read::read;
use super::rewrite::Planner;
use super::view::View;

impl Planner<'_> {
    /// Adds a line for the item to the files that had it by a star and no longer do. One that shows
    /// another file with a star has it by that one again.
    pub fn stars(&mut self, texts: &mut BTreeMap<PathBuf, String>) {
        let name = self.route.item.name.clone();
        let had = |file: &PathBuf| self.origin_of_item(self.before, file);
        let files: Vec<PathBuf> = self
            .with_stars
            .iter()
            .filter(|it| had(it) && !self.is_end(it))
            .cloned()
            .collect();
        for file in &files {
            let after = View::new(self.route.files, texts.clone());
            if after.has(file, &name) {
                continue;
            }
            let module = after.module(file);
            let star = module.imports.iter().filter(|it| it.is_star).find(|it| {
                let from = self.route.files.file(file, &it.written);
                from.as_deref() == Some(self.route.old)
            });
            let Some(star) = star else { continue };
            let (mut text, line) = show_again(&after.text(file), file, self.route, star);
            if self.adds_lists(file) {
                text = with_shown(&text, &name);
            }
            let mut with_line = texts.clone();
            with_line.insert(file.clone(), text);
            if self.stops(file, &with_line) {
                continue;
            }
            self.notes.push(format!("{}: {line}", self.called(file)));
            *texts = with_line;
        }
        let after = View::new(self.route.files, texts.clone());
        for file in files.iter().filter(|it| !after.has(it, &name)) {
            let (called, new) = (self.called(file), self.called(self.route.new));
            let why = format!("An import from {new} would load that too early");
            match self.user_of(file) {
                Some(user) => {
                    let user = self.called(&user);
                    self.problems.push(format!(
                        "{user} has `{name}` from {called}, which gets it no more. {why} ({called})"
                    ));
                }
                None => self.notes.push(format!(
                    "{called}: no longer has `{name}` for others. {why}"
                )),
            }
        }
    }

    /// Whether `file` is a program or a test, does not use the item, and shows it to nobody.
    fn is_end(&self, file: &Path) -> bool {
        let name = file.file_stem().unwrap_or_default().to_string_lossy();
        let is_test = name.starts_with("test_") || name.ends_with("_test");
        let module = self.before.module(file);
        let is_run = module.steps.iter().any(|it| it.is_main)
            || (module.acts_at.is_some() && module.own.is_empty());
        let is_shared = is_package(file) || file.ends_with("conftest.py");
        (is_test || is_run) && !is_shared && self.user_of(file).is_none()
    }

    /// A file that takes the item from `file`: by its name, as `api.take`, or by a star when it uses
    /// it.
    fn user_of(&self, file: &Path) -> Option<PathBuf> {
        let name = &self.route.item.name;
        let own = self.before.module(file);
        if own.uses.iter().any(|it| it.name == *name) {
            return Some(file.to_path_buf());
        }
        let mut others = self.scripts.iter().filter(|it| *it != file);
        let user = others.find(|other| {
            let text = self.before.text(other);
            if !(text.contains(name) && text.contains("import")) {
                return false;
            }
            let module = self.before.module(other);
            let is_here = |it: &str| self.route.files.file(other, it).as_deref() == Some(file);
            let mut imports = module.imports.iter().filter(|it| it.module.is_some());
            let is_used = module.uses.iter().any(|it| it.name == *name);
            imports.any(|it| {
                let has = it.entries.iter().any(|it| it.name == *name) || (it.is_star && is_used);
                has && is_here(&it.written)
            }) || read(&text, |source| {
                let of = (self.before, other.as_path(), &*module);
                !super::members::members(source, of, (file, name)).is_empty()
            })
        });
        user.cloned()
    }

    /// Whether `file` has the item by the name that it has in the old module.
    fn origin_of_item(&self, view: &View, file: &Path) -> bool {
        let name = &self.route.item.name;
        let origin = view
            .star_of(file, name)
            .and_then(|_| view.origin(file, name));
        let old = (self.route.old.to_string_lossy().into_owned(), name.clone());
        origin == Some(old)
    }

    /// Whether `file` shows the names of the old module by `__all__ = a.__all__ + […]`.
    fn adds_lists(&self, file: &Path) -> bool {
        let module = self.before.module(file);
        let is_open = module.listed.as_ref().is_some_and(|it| it.is_open);
        is_open && self.is_listed() && self.before.text(file).contains(".__all__")
    }

    /// The files in which a star brings another thing by the name of the item than before.
    pub fn covered(&mut self, after: &View) {
        let name = &self.route.item.name;
        let new = (self.route.new.to_string_lossy().into_owned(), name.clone());
        let old = (self.route.old.to_string_lossy().into_owned(), name.clone());
        for file in &self.with_stars {
            let was = self.before.origin(file, name);
            let is = after.origin(file, name);
            let is_other = was.is_some() && is.is_some() && was != is;
            if is_other && !(was == Some(old.clone()) && is == Some(new.clone())) {
                self.problems.push(format!(
                    "`{name}` is another one now, which a star brings ({})",
                    self.called(file)
                ));
            }
        }
    }

    /// Whether Python can no longer load `file` with these `texts`, or one of the two modules.
    pub fn stops(&self, file: &Path, texts: &BTreeMap<PathBuf, String>) -> bool {
        let after = View::new(self.route.files, texts.clone());
        let mut files = [file, self.route.old, self.route.new].into_iter();
        files.any(|it| {
            let was = failures(self.before, it, false);
            let mut is = failures(&after, it, false).into_iter();
            is.any(|it| !was.iter().any(|old| old.is(&it)))
        })
    }

    /// Whether somebody takes `name` from the old module: by an import, as `a.name`, in a text or by a
    /// star.
    pub fn is_taken(&self, name: &str, around: &[PathBuf]) -> bool {
        let (files, old) = (self.route.files, self.route.old);
        around.iter().any(|file| {
            let module = self.before.module(file);
            let is_old = |written: &str| files.file(file, written).as_deref() == Some(old);
            let mut imports = module.imports.iter().filter(|it| it.module.is_some());
            let is_followed = self.route.follows.contains(name) && !self.route.is_kept;
            let mut texts = module.texts.iter().filter(|it| {
                let end = end_of_old(files, old, file, &it.text);
                let is_it = |end| super::members::names_item(&it.text[end..], name);
                !(is_followed && it.is_path) && end.is_some_and(is_it)
            });
            imports.any(|it| {
                (it.is_star || it.entries.iter().any(|it| it.name == name)) && is_old(&it.written)
            }) || texts.next().is_some()
                || read(&self.before.text(file), |source| {
                    let found =
                        super::members::members(source, (self.before, file, &module), (old, name));
                    !found.is_empty()
                })
        })
    }

    /// Notes of the packages that lose the item for others.
    pub fn lost_by_package(&mut self, after: &View) {
        let (old, name) = (self.route.old, &self.route.item.name);
        let was_shown = self.before.module(old).shows(name);
        if is_package(old) && was_shown && !after.has(old, name) {
            let package = self.route.files.name(&module_path(old));
            self.notes.push(format!(
                "{}: `{package}` no longer has `{name}` for others",
                self.called(old)
            ));
        }
    }
}
