/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Macros of `macro_rules!` go by their order. One that arrives somewhere hides another one of its name
//! from all code behind it.

use super::execute::{Job, Written};
use super::item::first_of;
use super::needs::names;
use super::ownership::Owner;
use super::rust_syntax::{Condition, condition_of, unwrapped};
use super::world::{MACRO, Named, Place, Target, World, module_at};
use ra_ap_syntax::AstNode;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::Path;

/// The names of the macros whose order can matter: those that move, and those that a crate has more than
/// once.
fn doubled(job: &Job, world: &World) -> BTreeSet<String> {
    let crates: BTreeSet<&str> = job.plan.to.iter().map(|it| it.identity.as_str()).collect();
    let mut known: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut found = BTreeSet::new();
    let nodes = world.nodes().filter(|it| it.scope.start == 0);
    for owner in nodes.filter(|it| crates.contains(it.identity.as_str())) {
        let text = world.text(&owner.file);
        if !text.is_some_and(|it| it.contains("macro_rules!")) {
            continue;
        }
        let is_moved = job.plan.is_moved(&owner.file);
        let places = world.top(owner).map_or(Vec::new(), |it| it.siblings());
        for (place, name) in places.iter().flat_map(|place| {
            let own = place.scope().items.iter().filter(|it| it.is_by_order());
            own.map(move |it| (place, it.name.clone()))
        }) {
            let homes = known.entry(name.clone()).or_default();
            let home = format!("{} {:?} {}", place.krate(), owner.file, place.index());
            let is_new = homes.insert(home);
            if is_moved || name == job.name || homes.len() > 1 || !is_new {
                found.insert(name);
            }
        }
    }
    found
}

/// The call of a macro: the module and the place of it, with the names by which it needs macros there,
/// its own and those that its code calls. It is there under these conditions.
struct Call {
    place: Place,
    at: usize,
    names: Vec<String>,
    when: Condition,
}

/// The calls of the macros `wide` in a text, of those in the `item` or of the others.
fn calls(
    (world, file): (&World, &Path),
    wide: &BTreeSet<String>,
    (item, is_inside): (Option<&Range<usize>>, bool),
) -> Vec<Call> {
    let mut nodes = world.nodes_of(file).filter(|it| it.scope.start == 0);
    let Some(top) = nodes.next().and_then(|it| world.top(it)) else {
        return Vec::new();
    };
    let (text, edition) = (top.file.text.clone(), top.file.edition);
    if !wide.iter().any(|it| text.contains(&format!("{it}!"))) {
        return Vec::new();
    }
    let modules = top.siblings();
    let view = unwrapped(&text, edition);
    let code = names(view.tree.syntax(), &|_| false);
    let code = world.with_blocks(top.krate(), &view, code);
    let own = code.used.iter().filter(|it| it.is_called(&code));
    let own = own.filter(|it| it.parts.last().is_some_and(|it| wide.contains(it)));
    let own = own.filter(|it| {
        let is_in = item.is_some_and(|item| item.contains(&it.places[0]));
        is_in == is_inside
    });
    let found = own.filter_map(|it| {
        let place = module_at(&modules, it.places[0])?.clone();
        let is_alone = it.parts.len() == 1 && !it.is_global;
        let itself = is_alone.then(|| it.parts[0].clone());
        let inner = world.called_by(&place, it).into_iter().map(|(it, _)| it);
        let when = [world.conditions_of(&place), it.around.conditions.clone()].concat();
        Some(Call {
            names: itself.into_iter().chain(inner).collect(),
            at: it.places[0],
            when: condition_of(&when),
            place,
        })
    });
    found.collect()
}

/// For which builds a name is each of these macros.
fn builds(found: impl Iterator<Item = (String, Condition)>) -> BTreeMap<String, Condition> {
    let mut all: BTreeMap<String, Condition> = BTreeMap::new();
    for (key, when) in found {
        let own = all.entry(key).or_insert(Condition::False);
        *own = own.or(&when);
    }
    all
}

/// Whether a build has another macro of the name by its place at the second call than at the first one.
fn has_other(
    (before, was): (&World, &Call),
    (after, is): (&World, &Call),
    name: &str,
    moved: &dyn Fn(String) -> String,
) -> bool {
    let known = before.by_order(&was.place, was.at, name).into_iter();
    let known = known.chain(before.lookup(&was.place, name, MACRO));
    let known = builds(known.map(|it| (moved(it.target.numbered()), condition_of(&it.conditions))));
    let near = after.by_order(&is.place, is.at, name).into_iter();
    let near = near.filter(|it| it.target.item().is_some_and(Named::is_by_order));
    let near = builds(near.map(|it| (it.target.numbered(), condition_of(&it.conditions))));
    near.iter().any(|(key, when)| {
        let when = is.when.and(when);
        let known = known.get(key).cloned().unwrap_or(Condition::False);
        !when.implies(&known)
    })
}

/// Tells of the calls that get another macro by its place after the move.
pub(super) fn told(job: &Job, written: &mut Written) {
    let (before, after) = (job.plan.before(), job.plan.after(&written.texts));
    let names_of = &doubled(job, &before) | &doubled(job, &after);
    if names_of.is_empty() {
        return;
    }
    let crates = job.plan.to.iter();
    let wide = crates.flat_map(|it| before.callers_too(&it.identity, names_of.clone()));
    let wide: BTreeSet<String> = wide.collect();
    let is_folder = job.plan.later.is_some();
    let old = first_of(job.source, job.start)..first_of(job.source, job.end + 1);
    let new = after.text(job.target).and_then(|text| {
        let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let item = written.item.replace("\r\n", "\n").replace('\n', ending);
        let start = text.find(&item).filter(|_| !item.is_empty())?;
        Some(start..start + item.len())
    });
    let single = Single::of(job, (&before, &old), (&after, new.as_ref()));
    let moved = |key: String| match &single {
        _ if is_folder => super::folder::moved_key(job, &key),
        Some(single) => single.after(&key),
        None => key,
    };
    let files: BTreeSet<_> = after.nodes().map(|it| it.file.clone()).collect();
    let mut problems = BTreeSet::new();
    let mut compare = |file: &Path, was: Vec<Call>, is: Vec<Call>, is_moved: bool| {
        if was.len() != is.len() {
            return;
        }
        for (was, is) in was.iter().zip(&is) {
            let all: BTreeSet<&String> = was.names.iter().chain(&is.names).collect();
            let all = all.into_iter().filter(|it| names_of.contains(*it));
            for name in all.filter(|it| has_other((&before, was), (&after, is), it, &moved)) {
                let called = job.called(file);
                problems.insert(match is_moved {
                    true => {
                        format!(
                            "`{name}!` in {called} is another macro of that name in its new place"
                        )
                    }
                    false => format!(
                        "`{name}!` in {called} would be another macro of that name, which the move \
                         brings there"
                    ),
                });
            }
        }
    };
    for file in &files {
        let was_at = job.plan.was_at(file).to_path_buf();
        let own = (!is_folder && file == job.file).then_some(&old);
        let there = calls((&before, &was_at), &wide, (own, false));
        let own = new.as_ref().filter(|_| !is_folder && file == job.target);
        let here = calls((&after, file), &wide, (own, false));
        compare(file, there, here, job.plan.is_moved(file));
    }
    if let Some(new) = new.filter(|_| !is_folder) {
        let there = calls((&before, job.file), &wide, (Some(&old), true));
        let here = calls((&after, job.target), &wide, (Some(&new), true));
        compare(job.target, there, here, true);
    }
    written.problems.extend(problems);
}

/// A macro that moves on its own: what it is called with its number, before the move and after it. Those
/// behind it in the old module have a smaller number then.
struct Single {
    home: String,
    was: usize,
    is: String,
}

impl Single {
    fn of(
        job: &Job,
        (before, old): (&World, &Range<usize>),
        (after, new): (&World, Option<&Range<usize>>),
    ) -> Option<Self> {
        let named = |world: &World, owner: &Owner, span: &Range<usize>| {
            let places = world.places(&owner.identity, &owner.module.segments);
            let place = places
                .into_iter()
                .find(|it| it.file.owner.file == owner.file)?;
            let mut items = place.scope().items.iter();
            let index = items.position(|it| it.is_by_order() && span.contains(&it.span.start))?;
            Some(Target::Item(place, index).numbered())
        };
        let was = named(before, &job.plan.from[0], old)?;
        let is = named(after, &job.plan.to[0], new?)?;
        let (home, number) = split(&was);
        Some(Self {
            home: home.to_string(),
            was: number,
            is,
        })
    }

    fn after(&self, key: &str) -> String {
        match split(key) {
            (home, number) if home == self.home => match number.cmp(&self.was) {
                Ordering::Less => key.to_string(),
                Ordering::Equal => self.is.clone(),
                Ordering::Greater if number == 1 => home.to_string(),
                Ordering::Greater => format!("{home}#{}", number - 1),
            },
            _ => key.to_string(),
        }
    }
}

/// `shop crate::a::one` and 2 for `shop crate::a::one#2`.
fn split(key: &str) -> (&str, usize) {
    let (home, number) = key.rsplit_once('#').unwrap_or((key, "0"));
    (home, number.parse().unwrap_or(0))
}
