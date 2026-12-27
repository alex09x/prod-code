/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! What happens when Python loads a file. Its imports run one after the other, and a module that is
//! there already is not loaded again, not even when only half of it has run.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::files::{Found, folder, module_path};
use super::known::is_builtin;
use super::module::{Import, Module, Place};
use super::steps::{Act, Need, Step};
use super::view::View;

/// Why a file cannot be loaded.
#[derive(Clone, Debug)]
pub(super) struct Failure {
    /// Where it stops.
    pub file: PathBuf,
    pub at: usize,
    pub name: String,
    /// The module that is to have the name, or none when it is this one.
    pub from: Option<PathBuf>,
}

impl Failure {
    /// Whether it is the same one, wherever that stands now.
    pub fn is(&self, other: &Self) -> bool {
        (&self.file, &self.name, &self.from) == (&other.file, &other.name, &other.from)
    }
}

/// What a call can go to: the file and `make` or `Shop.make` there.
type Target = (PathBuf, String);

struct Loader<'v> {
    view: &'v View<'v>,
    /// The names that each module has so far.
    names: BTreeMap<PathBuf, BTreeSet<String>>,
    /// The modules of which all has run.
    done: BTreeSet<PathBuf>,
    /// Those that can have more, as they took everything from a package that is not here.
    open: BTreeSet<PathBuf>,
    failures: Vec<Failure>,
}

/// What Python would stop at when it loads `file`, as a module or as the program. It goes on behind
/// each failure: one that was there before the move says nothing of the others.
pub(super) fn failures(view: &View, file: &Path, is_program: bool) -> Vec<Failure> {
    let mut loader = Loader::new(view);
    loader.load(file, is_program);
    loader.failures
}

/// The files that have run when `file` is there, without itself.
pub(super) fn loaded_by(view: &View, file: &Path) -> BTreeSet<PathBuf> {
    let mut loader = Loader::new(view);
    loader.load(file, true);
    let loaded = loader.names.into_keys().filter(|it| it != file);
    loaded.collect()
}

impl<'v> Loader<'v> {
    fn new(view: &'v View<'v>) -> Self {
        Self {
            view,
            names: BTreeMap::new(),
            done: BTreeSet::new(),
            open: BTreeSet::new(),
            failures: Vec::new(),
        }
    }

    /// Loads the packages around `file`, and then the file.
    fn load(&mut self, file: &Path, is_program: bool) {
        let path = module_path(file);
        let around = path.ancestors().skip(1).map(|it| it.join("__init__.py"));
        let around: Vec<PathBuf> = around.take_while(|it| self.view.files.has(it)).collect();
        for package in around.into_iter().rev() {
            self.run(&package, false);
        }
        self.run(file, is_program);
    }

    fn run(&mut self, file: &Path, is_program: bool) {
        if self.names.contains_key(file) {
            return;
        }
        self.names.insert(file.to_path_buf(), BTreeSet::new());
        let module = self.view.module(file);
        for step in module.steps.iter().filter(|it| is_program || !it.is_main) {
            self.step(file, &module, step);
            self.bind(file, step.binds.iter().cloned());
        }
        self.done.insert(file.to_path_buf());
    }

    fn bind(&mut self, file: &Path, names: impl IntoIterator<Item = String>) {
        self.names
            .entry(file.to_path_buf())
            .or_default()
            .extend(names);
    }

    fn has(&self, file: &Path, name: &str) -> bool {
        self.names.get(file).is_some_and(|it| it.contains(name))
    }

    /// Whether the code of `file` binds `name`, but has not come to it yet.
    fn is_missing(&self, file: &Path, name: &str) -> bool {
        let is_there = self.has(file, name) || is_builtin(name);
        !is_there && self.view.has(file, name)
    }

    fn fail(&mut self, file: &Path, at: usize, name: &str, from: Option<&Path>) {
        let failure = Failure {
            file: file.to_path_buf(),
            at,
            name: name.to_string(),
            from: from.map(Path::to_path_buf),
        };
        if !self.failures.iter().any(|it| it.is(&failure)) {
            self.failures.push(failure);
        }
    }

    fn step(&mut self, file: &Path, module: &Module, step: &Step) {
        for need in &step.needs {
            self.need(file, need, &mut BTreeSet::new());
        }
        if let Some(import) = step.import {
            self.import(file, &module.imports[import], true);
        }
    }

    fn need(&mut self, file: &Path, need: &Need, seen: &mut BTreeSet<Target>) {
        if self.is_missing(file, &need.name) {
            return self.fail(file, need.at, &need.name, None);
        }
        // `models.Base` of a module that is still loading.
        if let Some((other, part)) = self.view.member(file, &need.name, &need.parts) {
            let is_loading = self.names.contains_key(&other) && !self.done.contains(&other);
            if is_loading && !self.has(&other, &part) && self.view.has(&other, &part) {
                return self.fail(file, need.at, &part, Some(&other));
            }
        }
        if need.is_called {
            for target in self.targets(file, &need.name, &need.parts) {
                self.call(target, seen);
            }
        }
    }

    fn call(&mut self, target: Target, seen: &mut BTreeSet<Target>) {
        if !seen.insert(target.clone()) {
            return;
        }
        let (file, name) = target;
        let module = self.view.module(&file);
        for act in module.bodies.functions.get(&name).into_iter().flatten() {
            match act {
                Act::Import(import) => self.import(&file, &module.imports[*import], false),
                Act::Need(need) => self.need(&file, need, seen),
            }
        }
    }

    /// What runs when `file` calls `name.parts()`.
    fn targets(&self, file: &Path, name: &str, parts: &[String]) -> Vec<Target> {
        let Some((file, name, parts)) = self.view.declared(file, name, parts) else {
            return Vec::new();
        };
        let module = self.view.module(&file);
        if module.bodies.bases.contains_key(&name) {
            let makers = ["__new__", "__init__", "__post_init__"].map(String::from);
            let methods = if parts.is_empty() {
                &makers[..]
            } else {
                &parts[..1]
            };
            let methods = methods
                .iter()
                .filter_map(|it| self.method(&file, &name, it, 0));
            return methods.collect();
        }
        if let (Some(class), [method]) = (module.bodies.objects.get(&name), parts.as_slice()) {
            let class = self.view.declared(&file, &class[0], &class[1..]);
            let class = class.filter(|(.., rest)| rest.is_empty());
            let method = class.and_then(|(file, name, _)| self.method(&file, &name, method, 0));
            return method.into_iter().collect();
        }
        match parts.is_empty() {
            true => vec![(file, name)],
            false => Vec::new(),
        }
    }

    /// The `method` of a class, which one that it is made of can have.
    fn method(&self, file: &Path, class: &str, method: &str, depth: usize) -> Option<Target> {
        let module = self.view.module(file);
        let own = format!("{class}.{method}");
        // `__init_subclass__` runs for the classes below, and is asked at the one above.
        if module.bodies.functions.contains_key(&own) {
            return Some((file.to_path_buf(), own));
        }
        let mut bases = module.bodies.bases.get(class).into_iter().flatten();
        bases.find_map(|base| {
            let (name, parts) = base.split_first().filter(|_| depth < 10)?;
            let (file, name, rest) = self.view.declared(file, name, parts)?;
            let is_class = rest.is_empty();
            is_class.then(|| self.method(&file, &name, method, depth + 1))?
        })
    }

    /// Runs an import. One in a function binds nothing in the module.
    fn import(&mut self, file: &Path, import: &Import, is_own: bool) {
        if import.place == Place::Types {
            return;
        }
        let names = import.entries.iter().map(|it| it.local.clone());
        let names: Vec<String> = names.filter(|_| is_own).collect();
        if import.module.is_none() {
            for entry in &import.entries {
                if let Some(found) = self.view.files.find(file, &entry.name) {
                    self.load_found(&found);
                }
            }
            return self.bind(file, names);
        }
        let Some(found) = self.view.files.find(file, &import.written) else {
            if import.is_star {
                self.open.insert(file.to_path_buf());
            }
            return self.bind(file, names);
        };
        self.load_found(&found);
        let path = found.path();
        let at = import.span.start;
        for entry in &import.entries {
            let other = found.file();
            if other.is_some_and(|it| self.has(it, &entry.name)) {
                continue;
            }
            // A package and a module of the same path are different things.
            let is_package = other.is_none_or(|it| folder(it) == path);
            let below = self.view.below(&path, &entry.name).filter(|_| is_package);
            if let Some(below) = below {
                self.load_found(&below);
                continue;
            }
            // An installed package can have the name of the folder, and wins.
            let Some(other) = other else { continue };
            // `__getattr__` can have any name, and a star from outside too, but for the ones that the
            // module binds itself.
            let is_open = self.view.module(other).is_open || self.open.contains(other);
            if !is_open || self.view.has(other, &entry.name) {
                self.fail(file, at, &entry.name, Some(other));
            }
        }
        if let Some(other) = found.file().filter(|_| import.is_star) {
            self.star(file, other, at);
        }
        self.bind(file, names);
    }

    /// `from other import *` in `file`.
    fn star(&mut self, file: &Path, other: &Path, at: usize) {
        let module = self.view.module(other);
        let there = self.names.get(other).cloned().unwrap_or_default();
        let path = module_path(other);
        let shown: BTreeSet<String> = match &module.listed {
            Some(listed) => listed.names().map(String::from).collect(),
            None => {
                let names = there.iter().filter(|it| !it.starts_with('_'));
                names.cloned().collect()
            }
        };
        let is_open = self.open.contains(other) || module.is_open;
        if self.open.contains(other) {
            self.open.insert(file.to_path_buf());
        } else if let Some(name) = shown
            .difference(&there)
            .find(|it| !is_open && self.view.below(&path, it).is_none())
        {
            self.fail(file, at, name, Some(other));
        }
        // Only half of the module has run, and what is not there yet does not come later.
        if !self.done.contains(other) {
            let own = self.view.module(file);
            let mut used = own.uses.iter().map(|it| it.name.as_str());
            let late = used.find(|it| {
                !own.binds(it) && !there.contains(*it) && self.view.shows_name(other, it)
            });
            if let Some(name) = late {
                self.fail(file, at, name, Some(other));
            }
        }
        self.bind(file, shown);
    }

    fn load_found(&mut self, found: &Found) {
        match found {
            Found::File(file) if file.extension().is_some_and(|it| it == "py") => {
                self.load(file, false);
            }
            // A stub does not run.
            Found::File(file) => {
                self.open.insert(file.clone());
            }
            Found::Folder(_) => {}
        }
    }
}

#[cfg(test)]
#[path = "tests/loading.rs"]
mod tests;
