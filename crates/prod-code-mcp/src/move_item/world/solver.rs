/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Follows names through imports. Those can lead to each other: `pub use a::*;` in the root and
//! `use super::*;` in `a`. Each question about a module is asked once, and all are answered again
//! until no answer changes any more.

use super::distinct::{distinct, is_same};
use super::scopes::{MACRO, TYPE};
use super::target::{By, Found, Target};
use super::{Place, World, conditions};
use ra_ap_syntax::Edition;
use std::collections::HashMap;
use std::sync::Arc;

/// What a name in a module means to code in another one.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Question {
    place: (usize, usize),
    name: String,
    kinds: u8,
    from: (usize, usize),
}

/// The same module, while its world is there. All those of other crates are alike.
fn id(place: &Place) -> (usize, usize) {
    match place.krate().is_empty() {
        true => (0, 0),
        false => (Arc::as_ptr(&place.file) as usize, place.index),
    }
}

/// How often all questions are answered at most. A chain of imports gets one step further each time.
const MOST_ROUNDS: usize = 100;

pub(super) struct Solver<'s, 'w> {
    world: &'s World<'w>,
    asked: Vec<(Question, Place, Place)>,
    answers: HashMap<Question, Vec<Found>>,
}

impl World<'_> {
    /// What `ask` gets when all that it depends on is known.
    pub(super) fn solve(&self, ask: impl Fn(&mut Solver) -> Vec<Found>) -> Vec<Found> {
        let mut solver = Solver {
            world: self,
            asked: Vec::new(),
            answers: HashMap::new(),
        };
        let mut found = Vec::new();
        for _ in 0..MOST_ROUNDS {
            let count = solver.asked.len();
            found = ask(&mut solver);
            let mut is_changed = false;
            // The later ones are those that the earlier ones need.
            for at in (0..solver.asked.len()).rev() {
                is_changed |= solver.answer(at);
            }
            if !is_changed && solver.asked.len() == count {
                break;
            }
        }
        self.answers.borrow_mut().extend(solver.answers);
        found
    }
}

impl<'w> Solver<'_, 'w> {
    pub(super) fn world(&self) -> &'_ World<'w> {
        self.world
    }

    /// What is known by now of `name` in `place` for code in `from`.
    pub fn ask(&mut self, place: &Place, (name, kinds): (&str, u8), from: &Place) -> Vec<Found> {
        let question = Question {
            place: id(place),
            name: name.to_string(),
            kinds,
            from: id(from),
        };
        if let Some(known) = self.world.answers.borrow().get(&question) {
            return known.clone();
        }
        if let Some(known) = self.answers.get(&question) {
            return known.clone();
        }
        self.answers.insert(question.clone(), Vec::new());
        self.asked.push((question, place.clone(), from.clone()));
        Vec::new()
    }

    /// Answers a question once more. True when the answer is another one.
    fn answer(&mut self, at: usize) -> bool {
        let (question, place, from) = self.asked[at].clone();
        let found = self.search(&place, (&question.name, question.kinds), &from);
        let found = distinct(found);
        let known = self.answers.get(&question);
        if known.is_some_and(|it| is_same(it, &found)) {
            return false;
        }
        self.answers.insert(question, found);
        true
    }

    fn search(&mut self, place: &Place, (name, kinds): (&str, u8), from: &Place) -> Vec<Found> {
        let world = self.world;
        let scope = place.scope();
        let mut found = Vec::new();
        // The module has another one that `from` cannot use.
        let mut is_hidden = false;
        for (index, item) in scope.items.iter().enumerate() {
            // No path leads to a macro without `use five;`, and that is one of the imports.
            let is_out = item.is_by_order() && id(place) != id(from);
            let is_it = item.name == name && item.kinds & kinds != 0 && !is_out;
            if !is_it || !world.is_open(item.visibility.as_deref(), place, from) {
                is_hidden |= is_it && conditions(&item.attributes).next().is_none();
                continue;
            }
            let below = [place.module(), &[name.to_string()]].concat();
            let modules = match &item.krate {
                Some(own) if own == "self" => world.places(place.krate(), &[]),
                Some(other) => {
                    let crates = world.crates_of(&place.file.owner);
                    // The first edition knows a crate by the name that this line gives it.
                    let known = crates.get(other).or_else(|| crates.get(&item.name));
                    let known = known.map(|it| world.places(it, &[]));
                    known.unwrap_or_default()
                }
                None if item.is_module => {
                    // `mod sys` can be there twice, for different builds.
                    let all = world.places(place.krate(), &below);
                    let own = all.iter().filter(|it| it.is_declared_by(place, item));
                    let own: Vec<Place> = own.cloned().collect();
                    if own.is_empty() { all } else { own }
                }
                None => Vec::new(),
            };
            let targets = match (modules.is_empty(), &item.krate) {
                (true, Some(other)) => vec![Target::Other(format!("::{other}"))],
                (true, None) => vec![Target::Item(place.clone(), index)],
                (false, _) => modules.into_iter().map(Target::Module).collect(),
            };
            found.extend(targets.into_iter().map(|target| Found {
                target,
                by: By::Own,
                conditions: conditions(&item.attributes).cloned().collect(),
            }));
        }
        // The new file gets its `mod x;` last.
        if kinds & TYPE != 0 && found.is_empty() {
            let below = [place.module(), &[name.to_string()]].concat();
            let mut added = world.added.iter();
            let is_one = |it: &&super::Added| {
                it.owner.identity == place.krate()
                    && it.owner.module.segments == below
                    && world.is_open(it.visibility.as_deref(), place, from)
            };
            if let Some(added) = added.find(is_one) {
                let modules = world.places(place.krate(), &below).into_iter();
                found.extend(modules.map(|it| Found {
                    target: Target::Module(it),
                    by: By::Own,
                    conditions: added.conditions.clone(),
                }));
            }
        }
        for (index, import) in scope.uses.iter().enumerate() {
            if import.local.as_deref() != Some(name) {
                continue;
            }
            let path = (import.parts.as_slice(), import.is_global);
            let brought = self.brought(place, path, kinds, By::Import(index));
            if !world.is_open(import.visibility.as_deref(), place, from) {
                is_hidden |= !brought.is_empty() && conditions(&import.attributes).next().is_none();
                continue;
            }
            for mut one in brought {
                one.by = By::Import(index);
                one.conditions
                    .extend(conditions(&import.attributes).cloned());
                found.push(one);
            }
        }
        // What a module declares or imports by name hides what a star brings.
        if is_hidden || found.iter().any(|it| it.conditions.is_empty()) {
            return found;
        }
        for (index, star) in scope.uses.iter().enumerate() {
            if star.local.is_some() || !world.is_open(star.visibility.as_deref(), place, from) {
                continue;
            }
            for mut one in self.by_star(place, index, (name, kinds), from) {
                one.by = By::Star(index);
                one.conditions.extend(conditions(&star.attributes).cloned());
                found.push(one);
            }
        }
        if found.is_empty() && kinds & !MACRO != 0 && world.is_open(None, place, from) {
            found.extend(self.by_calls(place, (name, kinds & !MACRO)));
        }
        if found.is_empty() && kinds & MACRO != 0 {
            if place.module().is_empty() {
                found.extend(world.exported(place.krate(), name));
            }
            if found.is_empty() && id(place) == id(from) {
                found.extend(world.macro_above(place, name));
            }
        }
        found
    }

    /// What the star of this index brings by `name`, as far as code in `from` can have it. `pub use a::*`
    /// shows others nothing that `a` has for its crate alone.
    fn by_star(
        &mut self,
        place: &Place,
        index: usize,
        (name, kinds): (&str, u8),
        from: &Place,
    ) -> Vec<Found> {
        let star = &place.scope().uses[index];
        let path = (star.parts.as_slice(), star.is_global);
        let mut found = Vec::new();
        for one in self.brought(place, path, TYPE, By::Star(index)) {
            match &one.target {
                Target::Module(module) => {
                    let mut own = self.ask(module, (name, kinds), place);
                    if id(from) != id(place) {
                        let known = self.ask(module, (name, kinds), from);
                        let known: Vec<String> = known.iter().map(|it| it.target.key()).collect();
                        own.retain(|it| known.contains(&it.target.key()));
                    }
                    found.extend(own);
                }
                Target::Item(at, item) => {
                    let mut variants = at.scope().items[*item].variants.iter();
                    if variants.any(|(it, own)| it == name && own & kinds != 0) {
                        found.push(Found {
                            target: Target::Variant(at.clone(), *item, name.to_string()),
                            by: By::Own,
                            conditions: Vec::new(),
                        });
                    }
                }
                _ => {}
            }
        }
        found
    }

    /// What the path of the import `by` leads to. In `use take::take;` the first one is not what the
    /// import itself brings.
    fn brought(&mut self, place: &Place, path: (&[String], bool), kinds: u8, by: By) -> Vec<Found> {
        self.lead(place, path, kinds, (place, Some(by)))
    }

    /// What the path in `place` leads to, for code in `from`.
    pub fn walk(
        &mut self,
        place: &Place,
        path: (&[String], bool),
        kinds: u8,
        from: &Place,
    ) -> Vec<Found> {
        self.lead(place, path, kinds, (from, None))
    }

    fn lead(
        &mut self,
        place: &Place,
        (parts, is_global): (&[String], bool),
        kinds: u8,
        (from, own): (&Place, Option<By>),
    ) -> Vec<Found> {
        let world = self.world;
        let Some(first) = parts.first() else {
            // `use ::*;` and `use {a, b};` have no path of their own.
            return Vec::new();
        };
        let module = place.module();
        let found = |target: Target| Found {
            target,
            by: By::Own,
            conditions: Vec::new(),
        };
        let kinds_of_first = if parts.len() > 1 { TYPE } else { kinds };
        let mut rest = 1;
        let is_old = place.file.edition == Edition::Edition2015;
        let mut starts: Vec<Found> = match first.as_str() {
            "crate" | "self" | "super" => {
                // `self::super::a` is `super::a`.
                let own = usize::from(first == "self");
                let supers = parts[own..].iter().take_while(|it| *it == "super").count();
                rest = (own + supers).max(1);
                let own = match first.as_str() {
                    "crate" => &[],
                    _ if supers <= module.len() => &module[..module.len() - supers],
                    _ => return Vec::new(),
                };
                let places = world.places(place.krate(), own);
                places
                    .into_iter()
                    .map(|it| found(Target::Module(it)))
                    .collect()
            }
            _ if is_global && !is_old => Vec::new(),
            name => {
                let places = match is_old {
                    true => world.places(place.krate(), &[]),
                    false => vec![place.clone()],
                };
                let mut all = Vec::new();
                for start in places {
                    let mut known = self.ask(&start, (name, kinds_of_first), from);
                    known.retain(|it| Some(it.by) != own || id(&start) != id(place));
                    all.extend(known);
                }
                all
            }
        };
        // `extern crate self as shop;` in the root is a name for all modules.
        let mut is_named = false;
        for root in world.places(place.krate(), &[]) {
            let mut items = root.scope().items.iter();
            if items.any(|it| it.krate.is_some() && it.name == *first) {
                is_named = true;
                if starts.is_empty() {
                    starts.extend(self.ask(&root, (first, TYPE), &root));
                }
            }
        }
        // `#[cfg(not(feature = "std"))] extern crate core as std;` leaves the others `std` itself.
        let is_partial = is_named && starts.iter().all(|it| !it.conditions.is_empty());
        if starts.is_empty() || is_partial {
            let crates = world.crates_of(&place.file.owner);
            let own = crates.get(first.as_str());
            let own = own.map(|it| world.places(it, &[])).unwrap_or_default();
            let own = own.into_iter().map(|it| found(Target::Module(it)));
            let known = starts.len();
            starts.extend(own);
            if starts.len() == known && is_partial && known > 0 {
                starts.push(found(Target::Other(format!("::{first}"))));
            }
        }
        if starts.is_empty() {
            return vec![found(Target::Other(format!("::{}", parts.join("::"))))];
        }
        for (index, part) in parts.iter().enumerate().skip(rest) {
            let is_last = index + 1 == parts.len();
            let kinds = if is_last { kinds } else { TYPE };
            let mut next = Vec::new();
            for one in starts {
                let below: Vec<Found> = match &one.target {
                    Target::Module(module) => self.ask(module, (part, kinds), from),
                    Target::Other(path) => vec![found(Target::Other(format!("{path}::{part}")))],
                    Target::Item(at, item) => {
                        let mut variants = at.scope().items[*item].variants.iter();
                        let is_one = variants.any(|(it, own)| it == part && own & kinds != 0);
                        let target = match is_one {
                            true => Target::Variant(at.clone(), *item, part.clone()),
                            // `Shop::open` goes with its type.
                            false => one.target.clone(),
                        };
                        vec![found(target)]
                    }
                    Target::Variant(..) => vec![found(one.target.clone())],
                };
                next.extend(below.into_iter().map(|mut it| {
                    it.conditions.extend(one.conditions.iter().cloned());
                    it
                }));
            }
            starts = next;
        }
        starts
    }
}
