/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Whether the files of a checkout still fit together after a move. The type checker does not run
//! the imports, and says nothing about files that it is not asked about.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::code::on_demand;
use super::files::{folder, module_path, split_dots};
use super::follow::Route;
use super::loading::{Failure, failures, loaded_by};
use super::members::{end_of_old, members, names_item};
use super::module::{Import, Module};
use super::read::{Source, all, around, children, read, span, string_text};
use super::view::View;
use crate::move_polyglot::specifiers::{display, loads_no_longer, loads_now};

pub(super) struct Change<'c> {
    pub before: &'c View<'c>,
    pub after: &'c View<'c>,
    pub route: &'c Route<'c>,
    pub root: &'c Path,
}

impl Change<'_> {
    fn called(&self, file: &Path) -> String {
        display(self.root, file)
    }

    fn at(&self, file: &Path, at: usize) -> String {
        let place = crate::signature::position_at(&self.after.text(file), at);
        let place = place.map_or(String::new(), |(line, col)| format!(":{line}:{col}"));
        format!("{}{place}", self.called(file))
    }

    /// What is wrong in `files`, which the move changes or which have to do with the two files.
    pub fn problems(&self, files: &BTreeSet<PathBuf>) -> Vec<String> {
        let mut found = Vec::new();
        for file in files {
            let (was, is) = (self.before.module(file), self.after.module(file));
            if is.has_errors && !was.has_errors {
                found.push(format!(
                    "it cannot be read as code any more ({})",
                    self.called(file)
                ));
            }
            for import in is.imports.iter().filter(|it| it.module.is_some()) {
                found.extend(self.in_import(file, import, &was));
            }
            found.extend(self.unknown(file, &was, &is));
            found.extend(self.not_followed(file));
        }
        found.extend(self.in_stub());
        found.extend(self.in_list());
        found.extend(self.on_demand(files));
        found.extend(self.behind_module());
        found.extend(self.endless(files));
        found.extend(self.in_loading(files));
        found
    }

    /// An import that leads to no module, or to one without the name.
    fn in_import(&self, file: &Path, import: &Import, was: &Module) -> Vec<String> {
        let files = self.after.files;
        let mut same = was.imports.iter().filter(|it| it.written == import.written);
        let place = || self.at(file, import.span.start);
        let Some(found) = files.find(file, &import.written) else {
            let is_new = same.next().is_none();
            let (dots, name) = split_dots(&import.written);
            let path = files.relative_path(file, &import.written);
            let is_there = path.is_some_and(|it| files.is_ignored(&it));
            if is_new && dots > 0 && !is_there {
                return vec![format!(
                    "`{}` leads to no module ({})",
                    import.written,
                    place()
                )];
            }
            // It can be the old module, and nothing tells which of several it is.
            let item = &self.route.item.name;
            let has_item = import.entries.iter().any(|it| it.name == *item);
            let old = module_path(self.route.old);
            let (starts, _) = files.starts_of(file, name);
            let mut paths = starts
                .iter()
                .map(|it| it.join(name.split('.').collect::<PathBuf>()));
            let is_old = dots == 0 && has_item && paths.any(|it| it == old);
            let is_gone = !self.after.has(self.route.old, item);
            return match is_old && is_gone && starts.len() > 1 {
                true => vec![format!(
                    "`{}` can be {}, and nothing tells ({})",
                    import.written,
                    self.called(self.route.old),
                    place()
                )],
                false => Vec::new(),
            };
        };
        let Some(other) = found.file() else {
            return Vec::new();
        };
        let had = |name: &str| {
            let mut same = was.imports.iter().filter(|it| it.written == import.written);
            let was_there = same.any(|it| it.entries.iter().any(|it| it.name == name));
            // One that was wrong before is none of the move.
            was_there && self.before.lacks(other, name)
        };
        let names = import
            .entries
            .iter()
            .filter(|it| self.after.lacks(other, &it.name) && !had(&it.name));
        let told = names.map(|it| {
            format!(
                "{} has no `{}` ({})",
                self.called(other),
                it.name,
                self.at(file, it.span.start)
            )
        });
        told.collect()
    }

    /// The names that `file` uses and had before, or that came with the item, and has no longer.
    fn unknown(&self, file: &Path, was: &Module, is: &Module) -> Vec<String> {
        let old = self.before.module(self.route.old);
        let has = |module: &Module, name: &str| module.binds(name);
        let mut told: Vec<String> = Vec::new();
        for it in &is.uses {
            let was_unknown =
                was.uses.iter().any(|old| old.name == it.name) && !self.before.has(file, &it.name);
            let is_known = has(was, &it.name) || has(&old, &it.name);
            if is_known && !was_unknown && !self.after.has(file, &it.name) {
                let problem = format!(
                    "it uses `{}` and does not have it ({})",
                    it.name,
                    self.called(file)
                );
                if !told.contains(&problem) {
                    told.push(problem);
                }
            }
        }
        // `global take` in a function of the old module gives a value to a name of that module.
        if file == self.route.old {
            let text = self.after.text(file);
            let name = &self.route.item.name;
            let places = read(&text, |source| assigned(source, name));
            told.extend(places.into_iter().map(|at| {
                format!(
                    "a function gives `{name}` a value, which is an import now ({})",
                    self.at(file, at)
                )
            }));
        }
        told
    }

    /// The uses of the old module that name the item in a text or take it from the module itself.
    fn not_followed(&self, file: &Path) -> Vec<String> {
        let (route, name) = (self.route, &self.route.item.name);
        if self.after.has(route.old, name) {
            return Vec::new();
        }
        let old = self.called(route.old);
        let module = self.after.module(file);
        let text = self.after.text(file);
        let mut places: Vec<(usize, String)> = Vec::new();
        for it in module.texts.iter().filter(|it| it.is_path) {
            let end = end_of_old(self.after.files, route.old, file, &it.text);
            if end.is_some_and(|end| names_item(&it.text[end..], name)) {
                places.push((it.at, format!("the text \"{}\"", it.text)));
            }
        }
        read(&text, |source| {
            for it in members(source, (self.after, file, &module), (route.old, name)) {
                let what = match it.is_by_text {
                    true => format!("\"{name}\" of `{}`", &text[it.span.clone()]),
                    false => format!("`{}`", &text[it.span.clone()]),
                };
                places.push((it.span.start, what));
            }
        });
        // By a star, or in another way in which nothing here changes it.
        let by_module = module.uses.iter().filter(|it| !it.parts.is_empty());
        for it in by_module {
            let found = self.after.member(file, &it.name, &it.parts);
            let is_it = found.is_some_and(|(other, part)| other == route.old && part == *name);
            let is_told = places.iter().any(|(at, _)| *at == it.span.start);
            if is_it && !is_told {
                let what = format!("`{}.{}`", it.name, it.parts.join("."));
                places.push((it.span.start, what));
            }
        }
        let told = places.into_iter().map(|(at, what)| {
            format!(
                "this use of {old} does not follow: {what} ({})",
                self.at(file, at)
            )
        });
        told.collect()
    }

    /// A stub that goes on telling the type checker that the old module has the item.
    fn in_stub(&self) -> Option<String> {
        let stub = self.route.old.with_extension("pyi");
        let has_item = self.after.files.has(&stub)
            && stub != self.route.old
            && self.after.module(&stub).binds(&self.route.item.name);
        has_item.then(|| {
            format!(
                "it describes {} and still has `{}` ({})",
                self.called(self.route.old),
                self.route.item.name,
                self.called(&stub)
            )
        })
    }

    /// `__all__.append("take")` and other ways to get the name there, which a change of the list does
    /// not reach.
    fn in_list(&self) -> Option<String> {
        let (old, name) = (self.route.old, &self.route.item.name);
        if self.after.has(old, name) {
            return None;
        }
        let text = self.after.text(old);
        let at = read(&text, |source| {
            let texts = all(source.root).into_iter();
            let mut texts = texts.filter(|it| it.kind() == "string");
            texts.find_map(|it| {
                let text = string_text(source, it)?;
                let is_it = text.split_whitespace().any(|it| it == name);
                let kinds = ["expression_statement", "call"];
                let mut outer = around(it).filter(|it| kinds.contains(&it.kind()));
                let is_list = outer.any(|it| source.text_of(it).starts_with("__all__"));
                (is_it && is_list).then(|| it.start_byte())
            })
        });
        at.map(|at| format!("`__all__` still gets `{name}` ({})", self.at(old, at)))
    }

    /// A module that loads its names on demand, and finds the item in the old module by a text.
    fn on_demand(&self, files: &BTreeSet<PathBuf>) -> Vec<String> {
        let (old, name) = (self.route.old, &self.route.item.name);
        if self.after.has(old, name) {
            return Vec::new();
        }
        let lazy = files.iter().filter(|it| {
            let module = self.after.module(it);
            module.own.contains_key("__getattr__")
        });
        let called = self.after.files.name(&module_path(old));
        let told = lazy.filter_map(|file| {
            let text = self.after.text(file);
            let at = read(&text, |source| on_demand(source, name, &called))?;
            Some(format!(
                "this use of {} does not follow: the text \"{name}\" ({})",
                self.called(old),
                self.at(file, at)
            ))
        });
        told.collect()
    }

    /// A package that has the item by the name of the module that it leaves. When Python loads that
    /// module, it puts the module in the place of the item.
    fn behind_module(&self) -> Option<String> {
        let (old, name) = (self.route.old, &self.route.item.name);
        let package = folder(old).join("__init__.py");
        let is_same = module_path(old)
            .file_name()
            .is_some_and(|it| it == name.as_str());
        let is_left = !self.after.text(old).trim().is_empty();
        let imported = self.after.module(&package);
        let mut imported = imported.import_of(name).into_iter();
        let is_from_new = imported.any(|(it, _)| {
            self.after.files.file(&package, &it.written).as_deref() == Some(self.route.new)
        });
        (is_same && is_left && is_from_new).then(|| {
            format!(
                "`{name}` of {} becomes the module {} when that is loaded. Give one of them another \
                 name first ({})",
                self.called(&package),
                self.called(old),
                self.called(&package)
            )
        })
    }

    /// A file that would load the new module now although that never comes to its end: a script with a
    /// loop at its top.
    fn endless(&self, files: &BTreeSet<PathBuf>) -> Option<String> {
        let new = self.route.new;
        let at = self.after.module(new).endless_at?;
        let loads = |view: &View, file: &Path| loaded_by(view, file).contains(new);
        let is_new = |file: &&PathBuf| loads(self.after, file) && !loads(self.before, file);
        let user = files.iter().filter(|it| *it != new).find(is_new)?;
        Some(format!(
            "{} would load {}, which never comes to its end ({})",
            self.called(user),
            self.called(new),
            self.at(new, at)
        ))
    }

    /// The modules that do something while they load, and that others of `files` load only now or no
    /// longer.
    pub fn acting(&self, files: &BTreeSet<PathBuf>) -> Vec<String> {
        let mut found: BTreeMap<(PathBuf, bool), Vec<String>> = BTreeMap::new();
        for file in files {
            let was = loaded_by(self.before, file);
            let is = loaded_by(self.after, file);
            let new = is.difference(&was).map(|it| (it.clone(), true));
            let gone = was.difference(&is).map(|it| (it.clone(), false));
            for other in new.chain(gone) {
                found.entry(other).or_default().push(self.called(file));
            }
        }
        let told = found.into_iter().filter_map(|((other, is_new), users)| {
            let view = if is_new { self.after } else { self.before };
            let at = view.module(&other).acts_at?;
            let (called, place) = (self.called(&other), self.at(&other, at));
            match is_new {
                true => loads_now(&users, &called, &place),
                false => loads_no_longer(&users, &called, "does something while it loads", &place),
            }
        });
        told.collect()
    }

    /// What Python cannot load any more.
    fn in_loading(&self, files: &BTreeSet<PathBuf>) -> Vec<String> {
        let (mut seen, mut told): (Vec<Failure>, _) = (Vec::new(), Vec::new());
        let programs = files
            .iter()
            .filter(|it| it.extension().is_none_or(|it| it == "py"));
        for file in programs {
            let module = self.after.module(file);
            let is_program = module.steps.iter().any(|it| it.is_main);
            for is_program in [false, true].into_iter().filter(|it| !it || is_program) {
                let was = failures(self.before, file, is_program);
                let is = failures(self.after, file, is_program).into_iter();
                // Python stops at the first one.
                let new = is.filter(|it| !was.iter().any(|old| old.is(it))).take(1);
                for failure in new {
                    if !seen.iter().any(|it| it.is(&failure)) {
                        told.push(self.told(&failure, file));
                        seen.push(failure);
                    }
                }
            }
        }
        told
    }

    fn told(&self, failure: &Failure, first: &Path) -> String {
        let (file, name) = (self.called(&failure.file), &failure.name);
        let place = self.at(&failure.file, failure.at);
        match &failure.from {
            None => format!("{file} needs `{name}` before it has it ({place})"),
            Some(from) if self.after.lacks(from, name) => {
                format!("{} has no `{name}` ({place})", self.called(from))
            }
            Some(from) => format!(
                "{file} needs `{name}` of {} while that is still loading, when {} is loaded first ({place})",
                self.called(from),
                self.called(first)
            ),
        }
    }
}

/// The places where a function gives the name of its module a value.
pub(super) fn assigned(source: &Source, name: &str) -> Vec<usize> {
    let globals = all(source.root)
        .into_iter()
        .filter(|it| it.kind() == "global_statement");
    let names = globals
        .flat_map(children)
        .filter(|it| source.text[span(*it)] == *name);
    names.map(|it| it.start_byte()).collect()
}
