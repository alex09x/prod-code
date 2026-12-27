/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The modules of a checkout, as they are or as a change leaves them.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::files::{Files, Found, module_path};
use super::known::is_standard;
use super::module::{Entry, Import, Module};
use super::read::read;
use crate::move_polyglot::edits::text_in;

pub(super) struct View<'f> {
    pub files: &'f Files,
    /// The texts that the change writes.
    texts: BTreeMap<PathBuf, String>,
    seen: RefCell<BTreeMap<PathBuf, Rc<Module>>>,
}

impl<'f> View<'f> {
    pub fn new(files: &'f Files, texts: BTreeMap<PathBuf, String>) -> Self {
        Self {
            files,
            texts,
            seen: RefCell::default(),
        }
    }

    pub fn text(&self, file: &Path) -> String {
        let changed = self.texts.get(file).cloned();
        changed.unwrap_or_else(|| text_in(file).unwrap_or_default())
    }

    pub fn module(&self, file: &Path) -> Rc<Module> {
        if let Some(module) = self.seen.borrow().get(file) {
            return module.clone();
        }
        let module = Rc::new(read(&self.text(file), Module::of));
        for import in &module.imports {
            self.choose(file, &module, import);
        }
        let mut seen = self.seen.borrow_mut();
        seen.insert(file.to_path_buf(), module.clone());
        module
    }

    /// Finds out which of several modules of one name an import is of, or whether it is of an
    /// installed package: by the names that it takes from there.
    fn choose(&self, file: &Path, module: &Module, import: &Import) {
        let plain = import.entries.iter().filter(|_| import.module.is_none());
        let plain = plain.map(|entry| {
            let uses = module.uses.iter().filter(|it| it.name == entry.local);
            let parts = uses.filter_map(|it| it.parts.get(entry.name.matches('.').count()));
            (entry.name.as_str(), parts.map(String::as_str).collect())
        });
        let names = import.entries.iter().map(|it| it.name.as_str());
        let whole = (import.written.as_str(), names.collect::<Vec<_>>());
        let whole = import.module.is_some().then_some(whole);
        for (written, names) in plain.chain(whole) {
            if written.starts_with('.') {
                continue;
            }
            let (starts, is_sure) = self.files.starts_of(file, written);
            let counts = starts
                .iter()
                .map(|it| (it, self.count(it, written, &names)));
            let counts: Vec<(&PathBuf, usize)> = counts.collect();
            // Of several the one with the most of the names.
            let most = counts.iter().map(|(_, count)| *count).max().unwrap_or(0);
            let fitting = counts
                .iter()
                .filter(|(_, count)| *count == most && most > 0);
            let mut fitting = fitting.map(|(it, _)| *it);
            let first = fitting.next();
            // One that Python surely searches is it, also with a name that is not there.
            let is_plain = is_sure && !is_standard(written);
            let is_above =
                |it: &&PathBuf| is_plain && file.starts_with(it) && !self.files.is_package(it);
            let start = match (first, starts.first()) {
                (Some(first), Some(best)) => {
                    let is_one = first != best || is_sure || fitting.next().is_none();
                    is_one.then(|| first.clone())
                }
                (_, best) => best.filter(is_above).cloned(),
            };
            self.files.choose(file, written, start);
        }
    }

    /// How many of `names` the module `written` that starts in `start` can have, and one more when
    /// there are none or it can have any.
    fn count(&self, start: &Path, written: &str, names: &[&str]) -> usize {
        let path = start.join(written.split('.').collect::<PathBuf>());
        let found = self.files.at(&path);
        let Some(file) = found.as_ref().and_then(Found::file) else {
            // A folder has only modules.
            let below = names.iter().filter(|it| self.below(&path, it).is_some());
            return below.count() + usize::from(names.is_empty());
        };
        let text = self.text(file);
        let is_open = ["import *", "__getattr__"]
            .iter()
            .any(|it| text.contains(it));
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        if names.is_empty() || is_open {
            return names.len() + 1;
        }
        let there = names.iter().filter(|name| {
            let mut words = text.split(|c: char| !is_word(c));
            words.any(|it| it == **name) || self.below(&path, name).is_some()
        });
        there.count()
    }

    /// The module that `name` is in the package or folder at `path`.
    pub fn below(&self, path: &Path, name: &str) -> Option<Found> {
        self.files.at(&path.join(name))
    }

    /// The path of the module or package that an entry of an import is, when it is one.
    pub fn module_of(&self, file: &Path, import: &Import, entry: &Entry) -> Option<PathBuf> {
        self.module_in(file, import, entry, 0)
    }

    fn module_in(
        &self,
        file: &Path,
        import: &Import,
        entry: &Entry,
        depth: usize,
    ) -> Option<PathBuf> {
        if import.module.is_none() {
            // `import a.b` binds `a`, and `import a.b as c` the other one.
            let first = entry.name.split('.').next()?;
            let start = self.files.start_of(file, &entry.name)?;
            let name = if entry.has_alias { &entry.name } else { first };
            return Some(start.join(name.split('.').collect::<PathBuf>()));
        }
        let from = self.files.find(file, &import.written)?;
        if let Some(other) = from.file().filter(|it| *it != file && depth < 10) {
            // With `from .app import app` in its package `app` is the object, and with
            // `from . import app` the module.
            let module = self.module(other);
            if module.own.contains_key(&entry.name) {
                return None;
            }
            if let Some((import, entry)) = module.import_of(&entry.name).last() {
                return self.module_in(other, import, entry, depth + 1);
            }
        }
        Some(self.below(&from.path(), &entry.name)?.path())
    }

    /// The module that the one at `path` has as `name`.
    fn module_below(&self, path: &Path, name: &str) -> Option<PathBuf> {
        if let Some(file) = self.files.at(path)?.file() {
            let module = self.module(file);
            if module.own.contains_key(name) {
                return None;
            }
            if let Some((import, entry)) = module.import_of(name).last() {
                return self.module_of(file, import, entry);
            }
        }
        Some(self.below(path, name)?.path())
    }

    /// The module that `name.parts` in `file` is, with the first of the parts that are none.
    pub fn module_by(&self, file: &Path, name: &str, parts: &[String]) -> Option<(PathBuf, usize)> {
        let (mut file, module) = (file.to_path_buf(), self.module(file));
        // A star can bring a module too.
        for _ in 0..10 {
            let module = self.module(&file);
            if module.binds(name) || module.imports.iter().all(|it| !it.is_star) {
                break;
            }
            let star = self.star_of(&file, name)?;
            file = self.files.file(&file, &star.written)?;
        }
        let module = if module.binds(name) {
            module
        } else {
            self.module(&file)
        };
        let imports = module.import_of(name).into_iter();
        let mut found = imports.filter_map(|(import, entry)| self.module_of(&file, import, entry));
        Some(self.along(found.next()?, parts))
    }

    /// The module that `parts` lead to from the one at `path`, and how many of them do.
    pub fn along(&self, mut path: PathBuf, parts: &[String]) -> (PathBuf, usize) {
        for (count, part) in parts.iter().enumerate() {
            match self.module_below(&path, part) {
                Some(next) => path = next,
                None => return (path, count),
            }
        }
        (path, parts.len())
    }

    /// The module that `name.parts` in `file` takes something of, and what: `Base` for
    /// `models.Base`.
    pub fn member(&self, file: &Path, name: &str, parts: &[String]) -> Option<(PathBuf, String)> {
        if parts.is_empty() {
            return None;
        }
        let (path, count) = self.module_by(file, name, parts)?;
        let part = parts.get(count)?.clone();
        Some((self.files.at(&path)?.file()?.to_path_buf(), part))
    }

    /// The file that declares what `name.parts` in `file` is, its name there, and the parts behind
    /// that.
    pub fn declared(
        &self,
        file: &Path,
        name: &str,
        parts: &[String],
    ) -> Option<(PathBuf, String, Vec<String>)> {
        let (mut file, mut name) = (file.to_path_buf(), name.to_string());
        let mut parts = parts.to_vec();
        for _ in 0..10 {
            let module = self.module(&file);
            if module.own.contains_key(&name) {
                return Some((file, name, parts));
            }
            if let Some((path, count)) = self.module_by(&file, &name, &parts) {
                let other = self.files.at(&path)?.file()?.to_path_buf();
                let rest = parts.split_off(count);
                let (first, rest) = rest.split_first()?;
                (file, name, parts) = (other, first.clone(), rest.to_vec());
                continue;
            }
            let imports = module.import_of(&name);
            let (written, next) = match imports.last() {
                Some((import, entry)) => (import.written.clone(), entry.name.clone()),
                None => (self.star_of(&file, &name)?.written, name.clone()),
            };
            let other = self.files.file(&file, &written)?;
            if other == file {
                return None;
            }
            (file, name) = (other, next);
        }
        None
    }

    /// Whether `from file import *` brings `name`.
    pub fn shows_name(&self, file: &Path, name: &str) -> bool {
        self.shows(file, name, &mut BTreeSet::new())
    }

    /// The import with a star in `file` that brings `name`.
    pub fn star_of(&self, file: &Path, name: &str) -> Option<Import> {
        let module = self.module(file);
        // Of two that bring it the last one wins.
        let mut stars = module.imports.iter().filter(|it| it.is_star);
        stars
            .rfind(|it| self.is_shown_by(file, it, name, &mut BTreeSet::new()))
            .cloned()
    }

    fn is_shown_by(
        &self,
        file: &Path,
        star: &Import,
        name: &str,
        seen: &mut BTreeSet<PathBuf>,
    ) -> bool {
        let Some(other) = self.files.file(file, &star.written) else {
            return false;
        };
        self.shows(&other, name, seen)
    }

    /// Whether `from file import *` brings `name`.
    fn shows(&self, file: &Path, name: &str, seen: &mut BTreeSet<PathBuf>) -> bool {
        if !seen.insert(file.to_path_buf()) {
            return false;
        }
        let module = self.module(file);
        let mut has = || {
            let mut stars = module.imports.iter().filter(|it| it.is_star);
            module.binds_at_run(name) || stars.any(|it| self.is_shown_by(file, it, name, seen))
        };
        module.shows(name) && has()
    }

    /// Whether `file` has `name`, by a star too.
    pub fn has(&self, file: &Path, name: &str) -> bool {
        self.module(file).binds(name) || self.star_of(file, name).is_some()
    }

    /// Whether nobody can take `name` from `file`: it does not have it, and shows all that it has.
    pub fn lacks(&self, file: &Path, name: &str) -> bool {
        self.lacks_in(file, name, &mut BTreeSet::new())
    }

    fn lacks_in(&self, file: &Path, name: &str, seen: &mut BTreeSet<PathBuf>) -> bool {
        if !seen.insert(file.to_path_buf()) {
            return true;
        }
        let module = self.module(file);
        let mut stars = module.imports.iter().filter(|it| it.is_star);
        let is_special = name.starts_with("__") && name.ends_with("__");
        let path = module_path(file);
        !(module.binds(name) || module.is_open || is_special)
            && self
                .below(&path, name)
                .filter(|_| path != file.with_extension(""))
                .is_none()
            && stars.all(|it| {
                let other = self.files.file(file, &it.written);
                other.is_some_and(|it| {
                    !self.shows(&it, name, &mut BTreeSet::new()) && self.lacks_in(&it, name, seen)
                })
            })
    }
}
