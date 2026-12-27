/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! Whether the names that the item uses mean the same in its new file.

use std::collections::BTreeSet;
use std::path::PathBuf;

use super::files::{folder, module_path};
use super::item::names_of;
use super::known::is_builtin;
use super::linked::assigned;
use super::members::members;
use super::module::Module;
use super::origins::is_same;
use super::read::{Node, Source, all, children, field, read, span, statements};
use super::rewrite::Planner;
use super::view::View;

/// Whether a statement is `str = str`.
fn gives_itself(source: &Source, statement: Node) -> bool {
    let assigned = children(statement).find(|it| it.kind() == "assignment");
    let side = |it: Node, name: &str| field(it, name).map(|it| source.text_of(it).to_string());
    assigned.is_some_and(|it| side(it, "left") == side(it, "right"))
}

/// Whether a statement gives a name a value that nobody can change: numbers, texts and tuples.
fn is_fixed(statement: Node) -> bool {
    let assigned = children(statement).find(|it| it.kind() == "assignment");
    let value = assigned.and_then(|it| field(it, "right"));
    let kinds = ["call", "list", "dictionary", "set", "lambda", "await"];
    let is_open = |it: &Node| kinds.contains(&it.kind()) || it.kind().ends_with("comprehension");
    value.is_some_and(|it| !all(it).iter().any(is_open))
}

impl Planner<'_> {
    /// Says so when the new file calls another thing by the name that the item needs.
    pub fn compare(&mut self, now: &View, name: &str) {
        let (old, new) = (self.route.old, self.route.new);
        let (here, there) = (self.before.origins(old, name), now.origins(new, name));
        let mut both = here.iter().zip(&there);
        let same = here.len() == there.len() && both.all(|(one, other)| is_same(one, other));
        if !same && !self.is_declared_alike(now, name) {
            let problem = format!(
                "`{name}` is another one in {} than in {}",
                self.called(new),
                self.called(old)
            );
            if !self.problems.contains(&problem) {
                self.problems.push(problem);
            }
        }
    }

    /// Whether the new module has `name` only as `str = str`, which is that of Python.
    fn is_itself(&self, now: &View, name: &str) -> bool {
        let new = self.route.new;
        let is_only =
            now.module(new).import_of(name).is_empty() && now.star_of(new, name).is_none();
        is_only
            && read(&now.text(new), |source| {
                let body = statements(source.root).into_iter();
                let mut own = body.filter(|it| names_of(source, *it).contains(&name));
                own.all(|it| gives_itself(source, it))
            })
    }

    /// Whether both files give `name` its value in the same words, as with
    /// `logger = logging.getLogger(__name__)`, and mean the same by each name in them.
    fn is_declared_alike(&self, now: &View, name: &str) -> bool {
        self.is_alike(now, name, &mut BTreeSet::new())
    }

    fn is_alike(&self, now: &View, name: &str, seen: &mut BTreeSet<String>) -> bool {
        if !seen.insert(name.to_string()) {
            return true;
        }
        // An object that a call makes is another one each time, but for these.
        let makers = [
            "getLogger(",
            "TypeVar(",
            "ParamSpec(",
            "NewType(",
            "namedtuple(",
            "compile(",
            "gettext",
        ];
        let words_in = |text: &str| {
            read(text, |source| {
                let body = statements(source.root);
                let mut own = body.iter().filter(|it| names_of(source, **it) == [name]);
                let first = own.next().filter(|_| own.next().is_none())?;
                let words = source.text_of(*first);
                let is_plain = match first.kind() {
                    "function_definition" => true,
                    // A function can give it another value by `global it`.
                    "expression_statement" => {
                        assigned(source, name).is_empty()
                            && (is_fixed(*first) || makers.iter().any(|it| words.contains(it)))
                    }
                    _ => false,
                };
                is_plain.then(|| (words.to_string(), span(*first)))
            })
        };
        let (old, new) = (self.route.old, self.route.new);
        let Some((here, whole)) = words_in(self.text) else {
            return false;
        };
        let there = words_in(&now.text(new));
        let mut uses = self.module.uses.iter();
        there.is_some_and(|(it, _)| it == here)
            && uses.all(|it| {
                let is_there = whole.contains(&it.span.start) && it.name != name;
                !is_there
                    || is_same(
                        &self.before.origin(old, &it.name),
                        &now.origin(new, &it.name),
                    )
                    || self.is_alike(now, &it.name, seen)
            })
    }

    /// Whether the new file has something of its own by the name of a function of Python that the item
    /// uses, or uses the one that the item is called like.
    pub fn compare_builtin(&mut self, now: &View, name: &str) {
        if is_builtin(name) && now.has(self.route.new, name) && !self.is_itself(now, name) {
            self.problems.push(format!(
                "`{name}` is another one in {} than in {}",
                self.called(self.route.new),
                self.called(self.route.old)
            ));
        }
    }

    /// Says so when the new file uses something else by the name of the item, which a star brings.
    pub fn tell_covered(&mut self, was: &str) {
        let (new, name) = (self.route.new, &self.route.item.name);
        let is_used = read(was, Module::of).uses.iter().any(|it| it.name == *name);
        let origin = self.before.origin(new, name).filter(|_| is_used);
        let is_own = origin == self.before.origin(self.route.old, name);
        if origin.is_some() && !is_own && self.before.star_of(new, name).is_some() {
            self.problems.push(format!(
                "{} uses another `{name}`, which a star brings",
                self.called(new)
            ));
        }
    }

    /// What the item does with the place where it stands, which is another one now.
    pub fn tell_ties(&mut self, was: &str) {
        let (item, old, new) = (self.route.item, self.route.old, self.route.new);
        let (from, to) = (self.called(old), self.called(new));
        let there = read(was, Module::of);
        for (name, at) in &item.globals {
            // Others can use what only functions give a value.
            let mut uses = self.module.uses.iter();
            let is_shared = uses.any(|it| it.name == *name && !item.lines.contains(&it.span.start))
                || read(self.text, |source| {
                    let mut places = assigned(source, name).into_iter();
                    places.any(|it| !item.lines.contains(&it))
                });
            if is_shared || self.module.own.contains_key(name) || there.binds(name) {
                let place = crate::signature::position_at(self.text, *at).unwrap_or_default();
                self.problems.push(format!(
                    "the item gives `{name}` of {from} a value, and cannot do that from {to} \
                     ({from}:{}:{})",
                    place.0, place.1
                ));
            }
        }
        let places = ["__file__", "__path__", "__package__", "__doc__", "__name__"];
        let is_apart = folder(old) != folder(new);
        let code = &self.text[item.lines.clone()];
        let is_logger = code.contains("getLogger(__name__)");
        // `pkgutil.get_data(__name__, "page.txt")`
        let looks = ["get_data(", "files(", "resource_", "PackageLoader("];
        let is_path = is_apart && looks.iter().any(|it| code.contains(it));
        for name in places.iter().filter(|it| item.needs.contains_key(**it)) {
            if *name == "__doc__" {
                self.notes
                    .push(format!("`__doc__` in the item is the text of {to} now"));
            } else if *name == "__name__" && !is_path {
                let name = self.route.files.name(&module_path(new));
                let note = format!("`__name__` in the item is `{name}` now");
                self.notes.extend((!is_logger).then_some(note));
            } else if is_apart {
                self.problems.push(format!(
                    "the item asks for the place of its file by `{name}`, and it goes to another folder"
                ));
            }
        }
        let name = &item.name;
        let is_used = there.uses.iter().any(|it| it.name == *name);
        if is_builtin(name) && is_used && !self.before.has(new, name) {
            self.problems.push(format!(
                "{to} uses the `{name}` of Python, and would have the item in its place"
            ));
        }
        let fixtures = read(self.text, |source| {
            super::ties::fixtures_of(source, old, item)
        });
        for fixture in fixtures {
            self.problems.push(format!(
                "pytest gives the item `{fixture}`, which it finds only in {from}. Move `{fixture}` first"
            ));
        }
    }

    /// Where another file writes `a.LIMIT = 9` for the old module `a`.
    pub fn assigned_by_others(&self, name: &str, around: &[PathBuf]) -> Option<String> {
        around.iter().find_map(|file| {
            let (module, text) = (self.before.module(file), self.before.text(file));
            let at = read(&text, |source| {
                let found = members(source, (self.before, file, &module), (self.route.old, name));
                found.iter().find(|it| it.is_target).map(|it| it.span.start)
            })?;
            let place = crate::signature::position_at(&text, at).unwrap_or_default();
            Some(format!("{}:{}:{}", self.called(file), place.0, place.1))
        })
    }
}
