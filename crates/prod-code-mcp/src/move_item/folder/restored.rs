/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a file no longer has after the move, although no path of it leads elsewhere: what a star over
//! the old parent brought, as `use super::*` has the imports of that as well and a star from outside
//! does not, and the macros that were there by their places, with those that these call.

use super::included::Included;
use super::paths::Paths;
use super::reach::{modules, way};
use crate::move_item::execute::{Job, Written};
use crate::move_item::needs::{
    Around, Closed, Functions, Line, Names, functions, names, with_lines_in,
};
use crate::move_item::opened::for_users;
use crate::move_item::ownership::Owner;
use crate::move_item::rust_syntax::{
    Condition, condition_of, either, is_known, unwrapped, without_implied,
};
use crate::move_item::world::{By, Found, MACRO, Place, TYPE, Target, World, module_at};
use ra_ap_syntax::AstNode;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// An import that a module gets, and what has to be open for that.
struct Wanted {
    /// The number of the module in its file.
    index: usize,
    line: Line,
    closed: Option<(Closed, Owner)>,
}

/// Gives the files of the module imports of their own for that, and those of its `users` for its macros.
pub(super) fn restored(job: &Job, users: &BTreeSet<PathBuf>, written: &mut Written) {
    let paths = Paths::of(job);
    let before = job.plan.before();
    let moved = job.plan.later.iter().flat_map(|it| &it.moved);
    let all: BTreeMap<&PathBuf, &PathBuf> = moved.collect();
    let old: BTreeSet<&&PathBuf> = all.values().collect();
    let others = users.iter().filter(|it| !old.contains(it));
    let own = all.iter().map(|(file, was)| (*file, *was));
    let mut files: Vec<(&PathBuf, &PathBuf)> = own.chain(others.map(|it| (it, it))).collect();
    // What a module gets here those below it can have by a star.
    files.sort_by_key(|(_, was)| {
        let own = before.nodes_of(was).next();
        own.map_or(0, |it| it.module.segments.len())
    });
    for (file, was) in files {
        let is_moved = all.contains_key(file);
        let both = Both {
            paths: &paths,
            before: &before,
            after: &job.plan.after(&written.texts),
            old: modules(&before, was),
            new: modules(&job.plan.after(&written.texts), file),
        };
        let included = match is_moved {
            true => super::included::of(&before, was),
            false => Vec::new(),
        };
        let has_any = |it: &str| (is_moved && it.contains("::*")) || it.contains('!');
        let Some(text) = both.after.text(file).filter(|it| has_any(it)) else {
            continue;
        };
        let view = unwrapped(&text, job.edition);
        let code = names(view.tree.syntax(), &|it| it.starts_with(char::is_uppercase));
        let krate = both.new.first().map_or("", Place::krate);
        let code = both.after.with_blocks(krate, &view, code);
        let how = (is_moved, included.as_slice());
        let mut wanted = both.names(&code, how);
        if is_moved {
            wanted.extend(both.traits(&code));
        }
        if wanted.is_empty() {
            continue;
        }
        let closed: Vec<(Closed, Owner)> =
            wanted.iter().filter_map(|it| it.closed.clone()).collect();
        for_users(job, &closed, written);
        let new = modules(&job.plan.after(&written.texts), file);
        let after = job.plan.after(&written.texts);
        let mut out = after.text(file).unwrap_or_default().to_string();
        // Each line moves what is behind it.
        for (index, place) in new.iter().enumerate().rev() {
            let mut lines: Vec<Line> = Vec::new();
            for it in wanted.iter().filter(|it| it.index == index) {
                match lines.iter_mut().find(|one| one.text == it.line.text) {
                    Some(one) => one.conditions = either(&one.conditions, &it.line.conditions),
                    None => lines.push(it.line.clone()),
                }
            }
            if !lines.is_empty() {
                out = with_lines_in(&out, place.scope().span.start, &lines, job.edition);
                let called = job.called(file);
                let told = lines
                    .iter()
                    .map(|it| format!("{called}: added `{}`", it.text));
                written.notes.extend(told);
            }
        }
        written.texts.insert(file.clone(), out);
    }
}

/// A file before the move and after it, with its modules.
struct Both<'b> {
    paths: &'b Paths,
    before: &'b World<'b>,
    after: &'b World<'b>,
    old: Vec<Place>,
    new: Vec<Place>,
}

impl Both<'_> {
    /// The module around a place in the new text, before the move and after it.
    fn at(&self, at: usize) -> Option<(&Place, &Place)> {
        let is = module_at(&self.new, at)?;
        Some((self.old.get(is.index())?, is))
    }

    /// The imports for the names that the code has lost, by itself or by the macros that it calls.
    fn names(&self, code: &Names, (is_moved, included): (bool, &[Included])) -> Vec<Wanted> {
        let mut asked: BTreeMap<(usize, String, u8), Vec<Around>> = BTreeMap::new();
        let own = code.used.iter().filter_map(|used| {
            let (was, is) = self.at(used.places[0])?;
            Some((used, code, was, is))
        });
        let others = included.iter().flat_map(|it| {
            let both = self.old.get(it.index).zip(self.new.get(it.index));
            let used = it.code.used.iter().filter(|it| it.depth == 0);
            both.into_iter()
                .flat_map(move |(was, is)| used.clone().map(move |used| (used, &it.code, was, is)))
        });
        for (used, code, was, is) in own.chain(others) {
            let mut add = |name: &str, kinds: u8, around: &Around| {
                let key = (is.index(), name.to_string(), kinds);
                asked.entry(key).or_default().push(around.clone());
            };
            let is_path = |parts: &[String], is_global: bool| {
                is_global || matches!(parts[0].as_str(), "crate" | "self" | "super")
            };
            if used.is_called(code) {
                for (name, own) in self.before.called_by(was, used) {
                    let mut around = used.around.clone();
                    around.conditions.extend(own);
                    add(&name, MACRO, &around);
                }
                let written = self.before.written_by(was, used).into_iter();
                let written = written.filter(|_| is_moved).flat_map(|it| it.used);
                for it in written.filter(|it| !is_path(&it.parts, it.is_global)) {
                    add(&it.parts[0], it.kinds, &it.around);
                }
            }
            if !is_path(&used.parts, used.is_global) && (is_moved || used.kinds == MACRO) {
                add(&used.parts[0], used.kinds, &used.around);
            }
        }
        let mut wanted = Vec::new();
        for ((index, name, kinds), around) in asked {
            let (was, is) = (&self.old[index], &self.new[index]);
            // An import beside another one that is there by its place would be ambiguous.
            if kinds == MACRO && self.has_other_macro((was, is), &name) {
                continue;
            }
            let lost = self.lost(was, is, (&name, kinds));
            let mut each = around.iter().map(|it| it.conditions.clone());
            let first = each.next().unwrap_or_default();
            let around = each.fold(first, |all, it| either(&all, &it));
            for (it, homes) in lost {
                let how = (&it, around.clone());
                wanted.extend(self.import(is, &homes, (&name, kinds), how));
            }
        }
        wanted
    }

    /// `use std::io::Write;` of the old parent, for `to.write_all(..)`
    fn traits(&self, code: &Names) -> Vec<Wanted> {
        let mut wanted = Vec::new();
        let mut members = code.members.clone();
        for used in code.used.iter().filter(|it| it.is_called(code)) {
            if let Some((was, _)) = self.at(used.places[0]) {
                let written = self.before.written_by(was, used).into_iter();
                members.extend(written.flat_map(|it| it.members));
            }
        }
        let mut seen = BTreeSet::new();
        for member in members {
            let Some((was, is)) = self.at(member.at) else {
                continue;
            };
            if !seen.insert((is.index(), member.name.clone())) {
                continue;
            }
            for (name, it, home) in traits(self.before, was, &member.name) {
                let key = self.paths.key(&it.target.key());
                let own = key.rsplit("::").next().unwrap_or_default();
                if self.after.has_trait(is, own, &key) {
                    continue;
                }
                let how = (&it, member.around.conditions.clone());
                wanted.extend(self.import(is, &[home], (&name, TYPE), how));
            }
        }
        wanted
    }

    /// Whether code calls a macro by its place that it did not call before the move, in some of the
    /// builds at least.
    fn has_other_macro(&self, (was, is): (&Place, &Place), name: &str) -> bool {
        let known = self.before.lookup(was, name, MACRO).into_iter();
        let known = known.map(|it| (self.paths.key(&it.target.numbered()), it.conditions));
        let known: Vec<(String, Vec<String>)> = known.collect();
        let left = self.after.lookup(is, name, MACRO).into_iter();
        let mut near = left.filter(|it| it.target.item().is_some_and(|it| it.is_by_order()));
        near.any(|it| {
            let key = it.target.numbered();
            let own = known.iter().filter(|(it, _)| *it == key);
            let own = own.map(|(_, it)| condition_of(it));
            let own = own.fold(Condition::False, |all, it| all.or(&it));
            !condition_of(&it.conditions).implies(&own)
        })
    }

    /// What a name had by a star before the move, or by the place of a macro, and does not have after it,
    /// with the modules that it comes from.
    fn lost(&self, was: &Place, is: &Place, (name, kinds): (&str, u8)) -> Vec<(Found, Vec<Place>)> {
        let known = self.before.lookup(was, name, kinds);
        let is_by_place = |it: &Found| it.target.item().is_some_and(|it| it.is_by_order());
        let is_brought = |it: &Found| match it.by {
            By::Star(_) => true,
            By::Import(_) | By::Call => false,
            _ => is_by_place(it),
        };
        if !known.iter().all(is_brought) {
            return Vec::new();
        }
        let left = self.after.lookup(is, name, kinds);
        let is_lost = |it: &Found| {
            let key = self.paths.key(&it.target.numbered());
            !left.iter().any(|it| it.target.numbered() == key)
        };
        let lost = known.into_iter().filter(is_lost);
        let homes = |it: &Found| -> Vec<Place> {
            let By::Star(index) = it.by else {
                return match &it.target {
                    Target::Item(home, _) => vec![home.clone()],
                    _ => Vec::new(),
                };
            };
            let star = &was.scope().uses[index];
            let modules = self.before.follow(was, &star.parts, star.is_global, TYPE);
            let modules = modules.into_iter().filter_map(|it| match it.target {
                Target::Module(it) => Some(it),
                _ => None,
            });
            let key = it.target.key();
            let has_it = |home: &Place| {
                let own = self.before.lookup(home, name, kinds);
                own.iter().any(|it| it.target.key() == key)
            };
            modules.filter(has_it).collect()
        };
        lost.map(|it| (homes(&it), it))
            .map(|(homes, it)| (it, homes))
            .collect()
    }

    /// The import of something that one of the modules `homes` has, for the module at `place`, with its
    /// conditions and with those `around` the code.
    fn import(
        &self,
        place: &Place,
        homes: &[Place],
        (name, kinds): (&str, u8),
        (it, around): (&Found, Vec<String>),
    ) -> Option<Wanted> {
        let key = self.paths.key(&it.target.key());
        let homes = homes.iter().flat_map(|it| {
            let module = self.paths.after(it.module());
            self.after.places(place.krate(), &module)
        });
        let (path, closed) = homes.into_iter().find_map(|home| {
            let own = self.after.lookup(&home, name, kinds).into_iter();
            let own = own.chain(brought(self.after, &home, &key));
            let own = own.into_iter().find(|it| it.target.key() == key)?;
            way(self.after, (&home, place), (name, &own))
        })?;
        let here = self.after.conditions_of(place);
        let mut conditions: Vec<String> = Vec::new();
        for it in it.conditions.iter().chain(&around) {
            if !here.contains(it) && is_known(it) && !conditions.contains(it) {
                conditions.push(it.clone());
            }
        }
        let user = Owner {
            module: crate::move_item::ModulePath {
                krate: place.file.owner.module.krate.clone(),
                segments: place.module().to_vec(),
            },
            ..place.file.owner.clone()
        };
        // `Write as Write` is `Write`, and `_` is what nobody has to name.
        let path = match path.split_once(" as ") {
            Some((path, other)) if path.rsplit("::").next() == Some(other) => path.to_string(),
            _ => path,
        };
        Some(Wanted {
            index: place.index(),
            line: Line {
                conditions: without_implied(conditions, &here),
                text: format!("use {path};"),
            },
            closed: closed.map(|it| (it, user)),
        })
    }
}

/// What the imports of the module lead to that give it no name of the thing: `use std::fmt::Write as _;`.
fn brought(world: &World, home: &Place, key: &str) -> Vec<Found> {
    let uses = home.scope().uses.iter().enumerate();
    let own = uses.filter(|(_, it)| it.local.as_deref() == Some("_"));
    let found = own.flat_map(|(index, one)| {
        let leads = world
            .follow(home, &one.parts, one.is_global, TYPE)
            .into_iter();
        leads.map(move |it| Found {
            by: By::Import(index),
            ..it
        })
    });
    found.filter(|it| it.target.key() == key).collect()
}

/// The traits with a function of that name which the module has by a star, by the names that they have
/// there, with the modules of the stars.
fn traits(world: &World, place: &Place, function: &str) -> Vec<(String, Found, Place)> {
    let stars = place.scope().uses.iter().filter(|it| it.local.is_none());
    let all = stars.flat_map(|it| traits_by(world, place, (&it.parts, it.is_global), function));
    all.collect()
}

/// The same for one star.
pub(super) fn traits_by(
    world: &World,
    place: &Place,
    (parts, is_global): (&[String], bool),
    function: &str,
) -> Vec<(String, Found, Place)> {
    let mut all = Vec::new();
    for it in world.follow(place, parts, is_global, TYPE) {
        let Target::Module(module) = &it.target else {
            continue;
        };
        for name in world.traits_in(module, place) {
            let path = [parts, std::slice::from_ref(&name)].concat();
            let own = world.follow(place, &path, is_global, TYPE);
            let own = own.into_iter().filter(|it| has(it, function));
            all.extend(own.map(|it| (name.clone(), it, module.clone())));
        }
    }
    all
}

/// Whether the trait has the function, as far as anybody here knows its functions.
fn has(it: &Found, function: &str) -> bool {
    match &it.target {
        Target::Other(path) => match functions(path) {
            Functions::Known(mut all) => all.any(|it| it == function),
            _ => false,
        },
        target => {
            let members = target.item().map(|it| it.members.iter());
            let mut members = members.into_iter().flatten();
            members.any(|(name, _)| name == function)
        }
    }
}
