/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The code that uses an item, and how it goes on having it when the item moves.

pub(super) mod clashes;
pub(super) mod doc_links;
pub(super) mod doc_text;
mod documentation;
mod examples;
mod imports;
mod in_macros;
mod leads;
mod library;
mod listed;
pub(super) mod methods;
pub(super) mod occurrences;
mod rewrite;

use super::arrive::Shape;
use super::globs::Moved;
use super::item::display;
use super::needs::Used;
use super::ownership::{Graph, Owner};
use super::world::{Added, Found, Place, TYPE, Target, World, sum};
use anyhow::Result;
pub(super) use listed::Hole;
use occurrences::{Occurrence, Wanted, occurrences};
use ra_ap_syntax::Edition;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

type Texts = BTreeMap<PathBuf, String>;

/// How often the users are looked through for what the change of another one has taken from them.
const MOST_ROUNDS: usize = 4;

pub(super) struct Callers<'c> {
    pub graph: &'c Graph,
    pub root: &'c Path,
    pub from: &'c [Owner],
    pub to: &'c [Owner],
    pub name: &'c str,
    pub shape: Shape,
    /// `#[cfg(unix)]` of the item in its new place.
    pub conditions: &'c [String],
    /// The files as they are before the move.
    pub before: World<'c>,
    /// The module that the move makes.
    pub added: &'c [Added],
    /// What shows the item by a star, when others can have it from there.
    pub shown: Option<&'c Moved<'c>>,
    /// Where the files have the name, by the sums of their texts.
    pub known: Known,
    /// The macros that name it where they are called.
    pub macros: OnceCell<BTreeSet<String>>,
}

/// The places of a name in the text of a file.
type Places = Rc<(Vec<Occurrence>, BTreeSet<usize>)>;

/// Those of the texts that were looked at.
pub(super) type Known = RefCell<HashMap<(PathBuf, u64), Places>>;

#[derive(Default)]
pub(super) struct Followed {
    pub notes: Vec<String>,
    pub problems: Vec<String>,
    /// The files that have the item, and have to be checked with those that change.
    pub users: BTreeSet<PathBuf>,
    /// The path that other crates go on having, when the new module is closed to them.
    pub others: Option<String>,
    /// A module on the way to the item is closed to somebody who had it.
    pub is_closed: bool,
    /// The modules of the files that have it.
    pub owners: Vec<Owner>,
}

/// A file with the item, as a part of its crate.
struct User {
    file: PathBuf,
    owners: Vec<Owner>,
    /// What it calls the item in its new place, if its crate knows the other one.
    path: Option<String>,
}

/// What a world calls the item in one of its modules, once for each crate that has the file.
pub(super) fn keys(owners: &[Owner], name: &str, is_module: bool) -> BTreeSet<String> {
    let key = |owner: &Owner| {
        let parts = owner.module.segments.iter().map(String::as_str);
        let path: Vec<&str> = ["crate"].into_iter().chain(parts).chain([name]).collect();
        let end = if is_module { "::" } else { "" };
        format!("{} {}{end}", owner.identity, path.join("::"))
    };
    owners.iter().map(key).collect()
}

fn parts_of(path: &str) -> (Vec<String>, bool) {
    let parts = path.trim_start_matches("::").split("::");
    (parts.map(String::from).collect(), path.starts_with("::"))
}

impl Callers<'_> {
    /// Lets the files go on having the item, in `texts`, which has the two modules without it and
    /// with it. Those of `bare` have the name in code that no syntax tree shows.
    pub fn follow(&self, texts: &mut Texts, bare: &BTreeSet<PathBuf>) -> Result<Followed> {
        let mut done = Followed::default();
        let users = self.users(texts, bare, &mut done);
        done.owners = users.iter().map(|it| it.owners[0].clone()).collect();
        // Another file is the old module in other builds, and its item has the same path.
        let old = &self.from[0];
        let has_other = self.before.has_other(old, self.name, self.shape.kinds);
        let has_twin = self.before.has_twin(old) || has_other;
        // What names the old module goes to the new one, and an import there shows the item to others.
        if !has_twin {
            for user in &users {
                self.rewrite(user, texts, false);
            }
        }
        self.show(texts, false, &mut done);
        let mut is_closed = has_twin || self.leaves_the_library(texts) || self.lacks_a_star(texts);
        for user in &users {
            is_closed |= !has_twin && self.rewrite(user, texts, true);
            is_closed |= self
                .lacks(user, texts, bare.contains(&user.file))
                .iter()
                .any(|it| {
                    let path = user.path.as_ref();
                    !path.is_some_and(|path| self.is_open(&self.after(texts), &it.place, path))
                });
        }
        let is_private = !self.shown.is_some_and(|it| it.is_open());
        if is_closed && !(is_private && users.is_empty()) {
            self.show(texts, true, &mut done);
        }
        // An import that one module gets can hide what a star showed the others.
        let mut seen = BTreeSet::new();
        for _ in 0..MOST_ROUNDS {
            let known = texts.clone();
            for user in &users {
                if !has_twin {
                    self.rewrite(user, texts, true);
                }
                let is_bare = bare.contains(&user.file);
                self.import((user, is_bare), texts, &mut seen, &mut done);
            }
            if *texts == known {
                break;
            }
        }
        for user in users.iter().filter(|_| !has_twin) {
            if self.rewrite(user, texts, true) {
                let problem = self.is_closed(user, &self.after(texts));
                done.problems.push(problem);
            }
        }
        done.is_closed = !done.problems.is_empty() || self.is_gone_for_others(texts);
        done.problems.sort();
        done.problems.dedup();
        if self.leaves_the_library(texts) {
            let old = &self.from[0].module;
            let path = format!("{}::{}", old.absolute(), self.name);
            done.others = (!self.is_gone_for_others(texts)).then_some(path);
        }
        if self.is_gone_for_others(texts) {
            done.notes.push(format!(
                "{} is closed to other crates, and they could name `{}` before",
                display(self.root, &self.to[0].file),
                self.name
            ));
        }
        Ok(done)
    }

    /// Whether some code besides the item uses it. `rest` is the old file without it.
    pub fn is_used(&self, file: &Path, rest: &str) -> bool {
        let texts = Texts::from([(file.to_path_buf(), rest.to_string())]);
        let mut done = Followed::default();
        !self.users(&texts, &BTreeSet::new(), &mut done).is_empty()
    }

    /// The places in the file of the new module that name the item by a path, or import it.
    pub fn named_in(&self, owner: &Owner) -> Vec<usize> {
        let old = &self.from[0];
        let has_other = || self.before.has_other(old, self.name, self.shape.kinds);
        let Some(text) = self.before.text(&owner.file) else {
            return Vec::new();
        };
        if self.before.has_twin(old) || has_other() {
            return Vec::new();
        }
        let modules = self.modules(&self.before, owner);
        let found = self.occurrences(&modules, &text).into_iter();
        let found = found.filter(|it| !it.is_bare() && !it.is_fixed);
        let found = found.filter(|it| !it.is_in_rules && !it.is_by_crate);
        found.map(|it| it.at).collect()
    }

    fn text(&self, texts: &Texts, file: &Path) -> String {
        let changed = texts.get(file).cloned();
        let on_disk = || self.graph.disk.text(file);
        changed.unwrap_or_else(|| on_disk().as_deref().unwrap_or_default().to_string())
    }

    fn after<'w>(&'w self, texts: &Texts) -> World<'w> {
        World::new(self.graph, texts.clone(), self.added)
    }

    /// The modules of a file, in the order of their numbers.
    fn modules(&self, world: &World, owner: &Owner) -> Vec<Place> {
        world.top(owner).map_or(Vec::new(), |it| it.siblings())
    }

    /// The files that name the item, besides that of the new module.
    fn users(&self, texts: &Texts, bare: &BTreeSet<PathBuf>, done: &mut Followed) -> Vec<User> {
        let files: BTreeSet<&PathBuf> = self.before.nodes().map(|it| &it.file).collect();
        let mut users = Vec::new();
        for file in files.into_iter().filter(|it| **it != self.to[0].file) {
            let text = self.text(texts, file);
            // `cfg_if! { if .. { pub use a::*; } }` does not name it.
            let has_star = text.contains("::*") && text.contains("! {");
            if !text.contains(self.name) && !has_star && !self.calls_macro(&text) {
                continue;
            }
            let owners = match self.graph.users(file, self.to) {
                Ok(owners) => owners,
                Err(error) => {
                    let top = self.graph.of_file(file).find(|it| it.scope.start == 0);
                    let modules = top.map_or(Vec::new(), |it| self.modules(&self.before, it));
                    if !self.occurrences(&modules, &text).is_empty() {
                        let called = display(self.root, file);
                        let problem = format!("{called} uses `{}`: {error:#}", self.name);
                        done.problems.push(problem);
                    }
                    continue;
                }
            };
            let modules = self.modules(&self.before, &owners[0]);
            // The compiler can tell what `call!(a::take)` makes of the name.
            if self.is_in_tokens(&modules, &text) {
                done.users.insert(file.clone());
            }
            if self.occurrences(&modules, &text).is_empty() && !bare.contains(file) {
                continue;
            }
            done.users.insert(file.clone());
            users.push(User {
                file: file.clone(),
                path: self.path_for(&owners),
                owners,
            });
        }
        users
    }

    /// Whether a file can call a macro that names the item there.
    fn calls_macro(&self, text: &str) -> bool {
        let macros = self.macros.get_or_init(|| {
            let krate = &self.from[0].identity;
            let is_it = |it: &Used| it.parts.len() == 1 && it.parts[0] == self.name;
            self.before
                .macros_with(krate, |body| body.used.iter().any(is_it))
        });
        macros.iter().any(|it| text.contains(&format!("{it}!")))
    }

    /// What a world calls the item in its old place, and in its new one.
    fn was(&self) -> BTreeSet<String> {
        self.keys(self.from)
    }

    fn is(&self) -> BTreeSet<String> {
        self.keys(self.to)
    }

    fn keys(&self, owners: &[Owner]) -> BTreeSet<String> {
        keys(&self.homes(owners), self.name, self.shape.is_module)
    }

    /// The modules that have the item for others. `#[macro_export]` puts a macro into the root of its
    /// crate.
    fn homes(&self, owners: &[Owner]) -> Vec<Owner> {
        let homes = owners.iter().cloned().map(|mut it| {
            if self.shape.is_exported {
                it.module.segments.clear();
            }
            it
        });
        homes.collect()
    }

    /// What a file calls the item in its new place, if its crate knows the other one.
    fn path_for(&self, owners: &[Owner]) -> Option<String> {
        let module = self.graph.caller_spelling(owners, &self.homes(self.to));
        let path = format!("{}::{}", module.ok()?, self.name);
        // `::kit::take` is `kit::take` where nothing else is called `kit`.
        let is_other = |it: &Found| match &it.target {
            Target::Module(it) => it.krate() != self.to[0].identity || !it.module().is_empty(),
            _ => true,
        };
        let is_plain = |krate: &str| {
            let places = self.modules(&self.before, &owners[0]);
            let mut names = places
                .iter()
                .flat_map(|it| self.before.lookup(it, krate, TYPE));
            owners[0].edition != Edition::Edition2015 && !names.any(|it| is_other(&it))
        };
        let plain = path.strip_prefix("::");
        let plain = plain.filter(|it| is_plain(it.split("::").next().unwrap_or(it)));
        Some(plain.map_or(path.clone(), String::from))
    }

    fn occurrences(&self, modules: &[Place], text: &str) -> Vec<Occurrence> {
        self.places_of_name(modules, text).0.clone()
    }

    /// The places that name the item, and those that have its name for something else.
    fn places_of_name(&self, modules: &[Place], text: &str) -> Places {
        let file = modules.first().map(|it| it.file.owner.file.clone());
        let key = (file.unwrap_or_default(), sum(text));
        if let Some(known) = self.known.borrow().get(&key) {
            return known.clone();
        }
        let wanted = Wanted {
            name: self.name,
            is_constant: self.shape.is_constant,
            keys: self.was(),
        };
        let found = Rc::new(occurrences(&self.before, (text, modules), &wanted));
        self.known.borrow_mut().insert(key, found.clone());
        found
    }

    fn is_closed(&self, user: &User, after: &World) -> String {
        let to = display(self.root, &self.to[0].file);
        let from = after.top(&user.owners[0]);
        let module = from.and_then(|it| after.closed_to(&self.to[0], &it));
        let why = module.map(|(module, file)| {
            let file = display(self.root, &file);
            format!(": `mod {module}` in {file} is closed to it")
        });
        format!(
            "{} uses `{}`, and cannot have it from {to}{}",
            display(self.root, &user.file),
            self.name,
            why.unwrap_or_default()
        )
    }

    /// Adds the lines by which others go on showing the item.
    fn show(&self, texts: &mut Texts, is_by_old: bool, done: &mut Followed) {
        let Some(shown) = self.shown else { return };
        let followed = shown.follow(texts, is_by_old);
        for (path, line) in followed.added {
            let note = format!("{}: added `{line}`", display(self.root, &path));
            if !done.notes.contains(&note) {
                done.notes.push(note);
            }
        }
        for path in followed.lost {
            done.notes.push(format!(
                "{}: a star showed `{}` to others and no longer does, as nothing can name it in {}",
                display(self.root, &path),
                self.name,
                display(self.root, &self.to[0].file)
            ));
        }
    }
}
