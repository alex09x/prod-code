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
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::clause::local_name;
use super::files::Files;
use super::graph::Graph;
use super::module::{Module, loads_of};
use super::parallel::each;
use super::read::{Problem, Source, modules_in, read};
use crate::move_polyglot::edits::text_in;
use crate::parameter_object::Language;

/// What is known already of each file.
type Known<T> = RefCell<HashMap<PathBuf, Rc<T>>>;

pub(super) struct View<'f> {
    pub files: &'f Files,
    /// The checkout as it is, for the files that the change leaves alone.
    base: Option<&'f View<'f>>,
    /// The texts that the change writes.
    texts: BTreeMap<PathBuf, String>,
    modules: Known<Result<Module, Problem>>,
    links: Known<Vec<PathBuf>>,
    loads: Known<Vec<PathBuf>>,
    shown: Known<Shown>,
}

fn known<T>(of: &Known<T>, file: &Path, make: impl FnOnce() -> Rc<T>) -> Rc<T> {
    if let Some(known) = of.borrow().get(file) {
        return known.clone();
    }
    let made = make();
    let mut known = of.borrow_mut();
    known.insert(file.to_path_buf(), made.clone());
    made
}

/// What a compiler does with the imports of a file.
struct Compiler {
    has_metadata: bool,
    keeps_imports: bool,
}

/// The modules that are loaded before the code of a file runs.
fn loaded_by(text: &str, file: &Path, compiler: &Compiler) -> Vec<String> {
    if compiler.keeps_imports {
        return modules_in(text, file);
    }
    let loads = read(text, file, |source| loads_of(source, compiler.has_metadata));
    loads.unwrap_or_default()
}

/// The names that a file shows, and whether only as a type.
#[derive(Default)]
pub(super) struct Shown {
    pub names: BTreeMap<String, bool>,
    /// There can be more.
    pub is_open: bool,
    /// The names of which two stars bring one each. Then the file shows neither.
    pub torn: BTreeSet<String>,
    /// The files that show the names themselves.
    from: BTreeMap<String, PathBuf>,
}

impl<'f> View<'f> {
    pub fn new(files: &'f Files) -> Self {
        Self {
            files,
            base: None,
            texts: BTreeMap::new(),
            modules: RefCell::default(),
            links: RefCell::default(),
            loads: RefCell::default(),
            shown: RefCell::default(),
        }
    }

    /// The checkout of `base` with these `texts`.
    pub fn after(base: &'f View<'f>, texts: BTreeMap<PathBuf, String>) -> Self {
        Self {
            base: Some(base),
            texts,
            ..Self::new(base.files)
        }
    }

    /// The view that has `file` as this one does.
    fn base_of(&self, file: &Path) -> Option<&'f View<'f>> {
        self.base.filter(|_| !self.texts.contains_key(file))
    }

    /// Puts what `make` makes of the text of each of `files` into the caches that `known` chooses,
    /// when it is not there yet. Many files are read at the same time.
    fn read<T: Send, K>(
        &self,
        files: &[PathBuf],
        known: impl for<'v> Fn(&'v View<'f>) -> &'v Known<K>,
        make: impl Fn(&str, &Path, &Compiler) -> T + Sync,
        done: impl Fn(&Path, T) -> K,
    ) {
        let owner = |file: &Path| self.base_of(file);
        let is_known = |file: &Path| match owner(file) {
            Some(base) => known(base).borrow().contains_key(file),
            None => known(self).borrow().contains_key(file),
        };
        let new = files.iter().filter(|it| !is_known(it));
        let new: Vec<(&PathBuf, Compiler)> = new.map(|it| (it, self.compiler(it))).collect();
        let texts = &self.texts;
        let made = each(&new, |(file, compiler)| match texts.get(*file) {
            Some(text) => make(text, file, compiler),
            None => make(&text_in(file).unwrap_or_default(), file, compiler),
        });
        for ((file, _), made) in new.iter().zip(made) {
            let made = Rc::new(done(file, made));
            let of = match owner(file) {
                Some(base) => known(base),
                None => known(self),
            };
            of.borrow_mut().insert(file.to_path_buf(), made);
        }
    }

    fn compiler(&self, file: &Path) -> Compiler {
        let settings = self.files.settings(file);
        Compiler {
            has_metadata: settings.has_metadata,
            // JavaScript has no types to leave out.
            keeps_imports: settings.keeps_imports
                || Language::of(file) != Some(Language::TypeScript),
        }
    }

    fn found(&self, file: &Path, modules: Vec<String>) -> Vec<PathBuf> {
        let files = modules.iter().filter_map(|it| self.files.find(file, it));
        files.collect()
    }

    /// Reads many files at the same time for `module`.
    pub fn read_modules(&self, files: &[PathBuf]) {
        let make = |text: &str, file: &Path, compiler: &Compiler| {
            read(text, file, |source| {
                Module::with(source, compiler.has_metadata)
            })
        };
        self.read(files, |view| &view.modules, make, |_, it| it);
    }

    /// The same for `links`.
    pub fn read_links(&self, files: &[PathBuf]) {
        let make = |text: &str, file: &Path, _: &Compiler| modules_in(text, file);
        self.read(
            files,
            |view| &view.links,
            make,
            |file, it| self.found(file, it),
        );
    }

    /// The same for `loads`.
    pub fn read_loads(&self, files: &[PathBuf]) {
        self.read(
            files,
            |view| &view.loads,
            loaded_by,
            |file, it| self.found(file, it),
        );
    }

    pub fn text(&self, file: &Path) -> String {
        let changed = self.texts.get(file).cloned();
        changed.unwrap_or_else(|| text_in(file).unwrap_or_default())
    }

    pub fn module(&self, file: &Path) -> Rc<Result<Module, Problem>> {
        if let Some(base) = self.base_of(file) {
            return base.module(file);
        }
        known(&self.modules, file, || {
            let has_metadata = self.compiler(file).has_metadata;
            let with = |source: &Source| Module::with(source, has_metadata);
            Rc::new(read(&self.text(file), file, with))
        })
    }

    /// The files that `file` imports, by its syntax alone. A compiler can leave some of them out.
    pub fn links(&self, file: &Path) -> Rc<Vec<PathBuf>> {
        if let Some(base) = self.base_of(file) {
            return base.links(file);
        }
        known(&self.links, file, || {
            let modules = modules_in(&self.text(file), file);
            Rc::new(self.found(file, modules))
        })
    }

    /// The files that `file` loads, in their order.
    pub fn loads(&self, file: &Path) -> Rc<Vec<PathBuf>> {
        if let Some(base) = self.base_of(file) {
            return base.loads(file);
        }
        known(&self.loads, file, || {
            let modules = loaded_by(&self.text(file), file, &self.compiler(file));
            Rc::new(self.found(file, modules))
        })
    }

    /// Whether `file` imports or shows something of `from`.
    pub fn takes(&self, file: &Path, from: &Path) -> bool {
        let module = self.module(file);
        let clauses = module.as_ref().as_ref().map(|it| it.clauses.as_slice());
        let mut clauses = clauses.unwrap_or_default().iter();
        clauses.any(|it| {
            it.source.is_some() && self.files.find(file, &it.module).as_deref() == Some(from)
        })
    }

    /// Whether the code of `other` runs when `file` loads.
    pub fn runs(&self, file: &Path, other: &Path) -> bool {
        let both = [file, other].map(Path::to_path_buf);
        let graph = Graph::of(self, &both[..1], &both.iter().cloned().collect());
        file != other && graph.id(other).is_some()
    }

    pub fn shown(&self, file: &Path) -> Rc<Shown> {
        known(&self.shown, file, || {
            Rc::new(self.collect(file, &mut BTreeSet::new()))
        })
    }

    fn collect(&self, file: &Path, seen: &mut BTreeSet<PathBuf>) -> Shown {
        let mut shown = Shown::default();
        if !seen.insert(file.to_path_buf()) {
            return shown;
        }
        let module = self.module(file);
        let Ok(module) = module.as_ref() else {
            shown.is_open = true;
            return shown;
        };
        shown.is_open = module.is_open;
        for (name, only) in &module.shown {
            shown.names.insert(name.clone(), *only);
            shown.from.insert(name.clone(), file.to_path_buf());
        }
        for star in module.clauses.iter().filter(|it| it.is_star) {
            let Some(other) = self.files.find(file, &star.module) else {
                shown.is_open = true;
                continue;
            };
            let mut more = self.collect(&other, seen);
            shown.is_open |= more.is_open;
            // What the file shows itself comes before what a star brings, and no star brings the
            // default export.
            let is_new = |name: &String| name != "default" && !module.shown.contains_key(name);
            shown.torn.extend(more.torn.into_iter().filter(is_new));
            for (name, only) in more.names.into_iter().filter(|(name, _)| is_new(name)) {
                let from = more.from.remove(&name).unwrap_or_default();
                let only = only || star.is_type;
                let is_torn = shown.from.get(&name).is_some_and(|first| {
                    *first != from && self.is_own(first, &name) && self.is_own(&from, &name)
                });
                if is_torn {
                    shown.torn.insert(name.clone());
                }
                let known = shown.names.entry(name.clone()).or_insert(only);
                *known &= only;
                shown.from.entry(name).or_insert(from);
            }
        }
        for name in &shown.torn {
            shown.names.remove(name);
        }
        shown
    }

    fn is_own(&self, file: &Path, name: &str) -> bool {
        let module = self.module(file);
        module.as_ref().as_ref().is_ok_and(|it| it.is_own(name))
    }

    /// The file or package in which the thing is that `file` calls `local`, and its name there.
    pub fn origin(&self, file: &Path, local: &str) -> Option<(String, String)> {
        self.origin_in(file, local, 0)
    }

    fn origin_in(&self, file: &Path, local: &str, depth: usize) -> Option<(String, String)> {
        let module = self.module(file);
        let module = module.as_ref().as_ref().ok()?;
        if module.declared.contains_key(local) {
            return Some((file.to_string_lossy().into_owned(), local.to_string()));
        }
        let text = self.text(file);
        let imports = module.clauses.iter().filter(|it| !it.is_export);
        let (source, name) = imports.into_iter().find_map(|it| {
            let entry = it
                .entries
                .iter()
                .find(|it| it.other == local)
                .map(|it| it.name.clone());
            let is_it = |span: &std::ops::Range<usize>| local_name(&text[span.clone()]) == local;
            let default = it
                .default
                .as_ref()
                .filter(|it| is_it(it))
                .map(|_| "default".to_string());
            let whole = it
                .namespace
                .as_ref()
                .filter(|it| is_it(it))
                .map(|_| "*".to_string());
            Some((it.module.clone(), entry.or(default).or(whole)?))
        })?;
        Some(match self.files.find(file, &source) {
            Some(other) => self.shown_in(&other, &name, depth + 1),
            None => (source.trim_start_matches("node:").to_string(), name),
        })
    }

    /// The same for what `file` shows as `name`.
    pub fn origin_of_shown(&self, file: &Path, name: &str) -> (String, String) {
        self.shown_in(file, name, 0)
    }

    fn shown_in(&self, file: &Path, name: &str, depth: usize) -> (String, String) {
        let here = (file.to_string_lossy().into_owned(), name.to_string());
        let module = self.module(file);
        let Ok(module) = module.as_ref() else {
            return here;
        };
        let listed = module
            .clauses
            .iter()
            .filter(|it| it.is_export)
            .find_map(|it| {
                let entry = it.entries.iter().find(|it| it.other == name)?;
                Some((it, entry))
            });
        if depth > 20 {
            return here;
        }
        if let Some((clause, entry)) = listed {
            return match clause
                .source
                .as_ref()
                .map(|_| self.files.find(file, &clause.module))
            {
                None => self.origin_in(file, &entry.name, depth + 1).unwrap_or(here),
                Some(None) => (clause.module.clone(), entry.name.clone()),
                Some(Some(other)) => self.shown_in(&other, &entry.name, depth + 1),
            };
        }
        if module.shown.contains_key(name) {
            return here;
        }
        let stars = module.clauses.iter().filter(|it| it.is_star);
        let mut others = stars.filter_map(|it| self.files.find(file, &it.module));
        let other = others.find(|it| self.shown(it).names.contains_key(name));
        other.map_or(here, |it| self.shown_in(&it, name, depth + 1))
    }
}
