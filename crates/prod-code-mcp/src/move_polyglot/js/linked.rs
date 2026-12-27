/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! Whether the files of a checkout still fit together after a move. Nothing checks that in
//! JavaScript before the code runs, and in TypeScript only for the files that somebody asks about.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};

use super::circle::new_failures;
use super::clause::{Clause, local_name};
use super::files::{folder, is_on_disk, is_relative};
use super::follow::Route;
use super::graph::{Graph, ids_in};
use super::markup::{code_of, is_markup};
use super::module::Module;
use super::read::read;
use super::steps::Chance;
use super::view::View;
use super::whole::uses;
use crate::move_item::ownership::normalize;
use crate::move_polyglot::specifiers::{loads_no_longer, loads_now, without_extension};
use crate::parameter_object::Language;

pub(super) struct Change<'c> {
    pub before: &'c View<'c>,
    pub after: &'c View<'c>,
    pub route: &'c Route<'c>,
    pub root: &'c Path,
}

impl Change<'_> {
    fn called(&self, file: &Path) -> String {
        crate::move_polyglot::specifiers::display(self.root, file)
    }

    fn at(&self, file: &Path, at: usize) -> String {
        self.place(file, &self.after.text(file), at)
    }

    fn place(&self, file: &Path, text: &str, at: usize) -> String {
        let place = crate::signature::position_at(text, at);
        let place = place.map_or(String::new(), |(line, col)| format!(":{line}:{col}"));
        format!("{}{place}", self.called(file))
    }

    /// What is wrong in `files`, which the move changes or which have to do with the two files.
    pub fn problems(&self, files: &BTreeSet<PathBuf>) -> Vec<String> {
        let mut found = Vec::new();
        for file in files {
            let (was, is) = (self.before.module(file), self.after.module(file));
            let is = match is.as_ref() {
                Ok(is) => is,
                Err((at, why)) => {
                    let place = self.at(file, *at);
                    found.push(format!(
                        "this file cannot be read, and it has the item: {why} ({place})"
                    ));
                    continue;
                }
            };
            let nothing = Module::default();
            let was = was.as_ref().as_ref().unwrap_or(&nothing);
            for clause in is.clauses.iter().filter(|it| it.source.is_some()) {
                found.extend(self.in_clause(file, clause, was));
            }
            found.extend(self.no_longer_shown(file));
            if Language::of(file) == Some(Language::JavaScript) {
                found.extend(self.in_code(file, was, is));
            }
            found.extend(self.not_followed(file));
            found.extend(self.in_template(file, was));
        }
        found.extend(self.in_types());
        found
    }

    /// An import that leads to no file, or to one without the name.
    fn in_clause(&self, file: &Path, clause: &Clause, was: &Module) -> Vec<String> {
        let place = || self.at(file, clause.span.start);
        let same = |it: &&Clause| it.source.is_some() && it.module == clause.module;
        let files = self.after.files;
        let is_new = !was.clauses.iter().any(|it| same(&it));
        let Some(other) = files.find(file, &clause.module) else {
            if is_new && is_relative(&clause.module) && !self.is_there(file, &clause.module) {
                return vec![format!(
                    "`{}` leads to no file ({})",
                    clause.module,
                    place()
                )];
            }
            let has_item = |name: &str| clause.entries.iter().any(|it| it.name == name);
            let name = self.route.item.exported().filter(|_| !is_new);
            let has_item = name.is_some_and(|name| {
                has_item(name) || clause.is_star || (name == "default" && clause.default.is_some())
            });
            if has_item && files.can_be(file, &clause.module, self.route.old) {
                return vec![format!(
                    "`{}` can be {}, and no settings tell ({})",
                    clause.module,
                    self.called(self.route.old),
                    place()
                )];
            }
            return Vec::new();
        };
        // `./a.js?raw` is the text of the file.
        if clause.module.contains('?') {
            return Vec::new();
        }
        let is_package = is_new && files.find_itself(file, &clause.module).is_none();
        if is_package && files.packages.depends(file, &clause.module) == Some(false) {
            return vec![format!(
                "the package around it does not depend on `{}` ({})",
                clause.module,
                place()
            )];
        }
        let shown = self.after.shown(&other);
        let before = self.before.shown(&other);
        let was_there = |name: &str| {
            let mut same = was.clauses.iter().filter(same);
            let had = same.any(|it| {
                it.entries.iter().any(|it| it.name == name)
                    || (name == "default" && it.default.is_some())
            });
            // One that was wrong before is none of the move.
            !had || before.names.contains_key(name)
        };
        let names = clause
            .entries
            .iter()
            .map(|it| (it.name.as_str(), it.span.start));
        let default = clause.default.iter().map(|it| ("default", it.start));
        let missing = names.chain(default).filter(|(name, _)| {
            !shown.is_open && !shown.names.contains_key(*name) && was_there(name)
        });
        let told = missing.map(|(name, at)| {
            format!(
                "{} does not export `{name}` ({})",
                self.called(&other),
                self.at(file, at)
            )
        });
        told.collect()
    }

    /// Whether `module` in `file` leads to something that git ignores, or to where an import of the
    /// old file led.
    fn is_there(&self, file: &Path, module: &str) -> bool {
        let whole = |file: &Path, module: &str| normalize(&folder(file).join(module));
        let path = whole(file, module);
        let old = self.before.module(self.route.old);
        let clauses = old.as_ref().as_ref().map(|it| it.clauses.as_slice());
        let mut clauses = clauses.unwrap_or_default().iter();
        is_on_disk(&path) || clauses.any(|it| whole(self.route.old, &it.module) == path)
    }

    /// The names that others can no longer get from `file`.
    fn no_longer_shown(&self, file: &Path) -> Vec<String> {
        let (before, after) = (self.before.shown(file), self.after.shown(file));
        let own = self
            .route
            .item
            .exported()
            .filter(|_| file == self.route.old);
        let lost = before
            .names
            .iter()
            .filter_map(|(name, was_type)| match after.names.get(name) {
                None if after.torn.contains(name) => Some(format!(
                    "two of its `export *` bring another `{name}` each now, so that it exports none"
                )),
                None if Some(name.as_str()) != own => {
                    Some(format!("it no longer exports `{name}`"))
                }
                Some(true) if !was_type => Some(format!("it exports `{name}` as a type only")),
                _ => None,
            });
        lost.map(|what| format!("{what} ({})", self.called(file)))
            .collect()
    }

    /// What can no longer be loaded, and what perhaps cannot.
    pub fn in_loading(&self, files: &BTreeSet<PathBuf>) -> (Vec<String>, Vec<String>) {
        let (mut sure, mut maybe) = (Vec::new(), Vec::new());
        for (start, it) in new_failures(self.before, self.after, files) {
            let (file, from) = (self.called(&it.file), self.called(&it.from));
            let (name, place) = (&it.name, self.at(&it.file, it.at));
            if it.file == it.from {
                sure.push(format!(
                    "{file} needs `{name}` before it has a value ({place})"
                ));
                continue;
            }
            let why = match start == it.from {
                true => format!("{from} loads {file} first"),
                false => format!("{from} runs later when {} is loaded", self.called(&start)),
            };
            let can = if it.chance == Chance::Sure {
                "needs"
            } else {
                "can need"
            };
            let told =
                format!("{file} {can} `{name}` of {from} while it loads, and {why} ({place})");
            match it.chance {
                Chance::Small => maybe.push(told),
                _ => sure.push(told),
            }
        }
        (sure, maybe)
    }

    /// The one of the two files that does something while it loads, when others of `files` load it
    /// only now, or no longer.
    pub fn acting(&self, files: &BTreeSet<PathBuf>) -> Vec<String> {
        let (before, after, old) = (self.before, self.after, self.route.old);
        // The ones of `files` that run `other` in the one view and do not in the other.
        let users = |is: &View, was: &View, other: &Path| -> Vec<String> {
            let users = |view| {
                let graph = Graph::of(view, files, files);
                let above = graph.id(other).map(|it| graph.above([it]));
                let above = above.unwrap_or_default();
                let users = ids_in(&above).map(|it| graph.files[it].clone());
                users.collect::<BTreeSet<_>>()
            };
            let (is, was) = (users(is), users(was));
            let new = files.iter().filter(|it| *it != other && is.contains(*it));
            let new = new.filter(|it| !was.contains(*it));
            new.map(|it| self.called(it)).collect()
        };
        let now = [old, self.route.new].into_iter().filter_map(|other| {
            let module = after.module(other);
            let at = module.as_ref().as_ref().ok()?.acts_at?;
            let users = users(after, before, other);
            loads_now(&users, &self.called(other), &self.at(other, at))
        });
        let mut told: Vec<String> = now.collect();
        let module = after.module(old);
        if let Ok(module) = module.as_ref() {
            let mut silent = module.clauses.iter().filter(|it| it.is_silent());
            let silent = silent.find(|it| !it.is_export && it.source.is_some());
            let what = match (module.acts_at, silent) {
                (Some(at), _) => Some(("does something while it loads".to_string(), at)),
                (None, Some(it)) => Some((
                    format!("imports `{}` for what that does", it.module),
                    it.span.start,
                )),
                _ => None,
            };
            let gone = what.and_then(|(what, at)| {
                let users = users(before, after, old);
                loads_no_longer(&users, &self.called(old), &what, &self.at(old, at))
            });
            told.extend(gone);
        }
        told
    }

    /// What JavaScript says only when it runs.
    fn in_code(&self, file: &Path, was: &Module, is: &Module) -> Vec<String> {
        let mut found = Vec::new();
        for (at, why) in &is.problems {
            if !was.problems.iter().any(|(_, it)| it == why) {
                found.push(format!("{why} ({})", self.at(file, *at)));
            }
        }
        let old = self.before.module(self.route.old);
        let old_text = self.before.text(self.route.old);
        let text = self.before.text(file);
        let names = |module: &Module, text: &str| {
            let mut names = module.imported(text);
            names.extend(module.declared.keys().cloned());
            names
        };
        let mut known = names(was, &text);
        known.extend(
            old.as_ref()
                .as_ref()
                .map(|it| names(it, &old_text))
                .unwrap_or_default(),
        );
        for name in is
            .unknown
            .difference(&was.unknown)
            .filter(|it| known.contains(*it))
        {
            found.push(format!(
                "it uses `{name}` and does not have it ({})",
                self.called(file)
            ));
        }
        for name in is.written.difference(&was.written) {
            let place = self.called(file);
            found.push(format!(
                "it assigns to `{name}`, which is an import now ({place})"
            ));
        }
        found
    }

    fn not_followed(&self, file: &Path) -> Vec<String> {
        let (route, text) = (self.route, self.after.text(file));
        let Some(name) = route.item.exported() else {
            return Vec::new();
        };
        // The old file still shows it by a list.
        if file == route.old || self.after.shown(route.old).names.contains_key(name) {
            return Vec::new();
        }
        let uses = read(&text, file, |source| {
            uses(source, route.files, file, route.old, name)
        });
        let uses = uses.unwrap_or_default();
        let members = uses
            .members
            .iter()
            .map(|it| (it.start, format!("`{}`", &text[it.clone()])));
        // A mock matters to a test that gets the item from its new file.
        let has_mocks = !uses.mocks.is_empty() && self.reaches_new(file);
        let mocks = uses.mocks.iter().filter(|_| has_mocks);
        let others = uses.others.iter().chain(mocks).cloned().chain(members);
        let called = self.called(route.old);
        let told = others.map(|(at, what)| {
            format!(
                "this use of {called} does not follow: {what} ({})",
                self.at(file, at)
            )
        });
        told.collect()
    }

    /// Whether `test` loads the new file by another way than the old one, which it has replaced.
    fn reaches_new(&self, test: &Path) -> bool {
        let both = [test, self.route.new].map(Path::to_path_buf);
        let exact: BTreeSet<PathBuf> = both.iter().cloned().collect();
        let mut graph = Graph::of(self.after, &both[..1], &exact);
        if let Some(old) = graph.id(self.route.old) {
            graph.loads[old].clear();
        }
        let start = graph.id(test).into_iter();
        let reached = graph.below(start);
        graph.id(self.route.new).is_some_and(|it| reached[it])
    }

    /// `a.take` in the markup of a component, which nothing here reads.
    fn in_template(&self, file: &Path, was: &Module) -> Option<String> {
        let name = self.route.item.exported().filter(|_| is_markup(file))?;
        let text = self.before.text(file);
        let code = code_of(&text, file);
        let whole = was.clauses.iter().find_map(|it| {
            let found = self.before.files.find(file, &it.module);
            let is_old = !it.is_export && found.as_deref() == Some(self.route.old);
            it.namespace.clone().filter(|_| is_old)
        })?;
        let member = format!("{}.{name}", local_name(&text[whole]));
        let is_word = |at: Range<usize>| {
            let is_part = |c: char| c.is_alphanumeric() || "_$.".contains(c);
            let before = text[..at.start].chars().next_back();
            let behind = text[at.end..].chars().next();
            !(before.is_some_and(is_part) || behind.is_some_and(|c| is_part(c) && c != '.'))
        };
        let mut places = text.match_indices(&member).map(|(at, _)| at);
        let at =
            places.find(|at| code.as_bytes()[*at] == b' ' && is_word(*at..at + member.len()))?;
        Some(format!(
            "this use of {} does not follow: `{member}` ({})",
            self.called(self.route.old),
            self.place(file, &text, at)
        ))
    }

    /// Types that somebody wrote for the old file, and which still have the item.
    fn in_types(&self) -> Option<String> {
        let (old, name) = (self.route.old, self.route.item.exported()?);
        let path = old.to_string_lossy();
        let base = without_extension(&path);
        let endings = [".d.ts", ".d.mts", ".d.cts"].into_iter();
        let mut types = endings.map(|it| PathBuf::from(format!("{base}{it}")));
        let types = types.find(|it| self.before.files.scripts.contains(it) && it != old)?;
        let has_item = self.before.shown(&types).names.contains_key(name);
        has_item.then(|| {
            format!(
                "it describes {} and still has `{name}` ({})",
                self.called(old),
                self.called(&types)
            )
        })
    }
}
