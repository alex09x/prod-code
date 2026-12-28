/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a name in a module leads to.

use super::scopes::{Named, TYPE, conditions};
use super::target::{By, Found, Target};
use super::{Place, World};
use crate::move_item::rust_syntax::{Condition, condition_of};
use ra_ap_syntax::Edition;

impl World<'_> {
    /// What `name` can mean in the module at `place`, for the `kinds` of names asked for.
    pub fn lookup(&self, place: &Place, name: &str, kinds: u8) -> Vec<Found> {
        self.solve(|solver| solver.ask(place, (name, kinds), place))
    }

    /// What the path of an import means in the module at `place`, as far as that can use it.
    pub fn follow(
        &self,
        place: &Place,
        parts: &[String],
        is_global: bool,
        kinds: u8,
    ) -> Vec<Found> {
        self.solve(|solver| solver.walk(place, (parts, is_global), kinds, place))
    }

    /// What a path in the code of the module means. An import goes by the names of the crate before
    /// the edition of 2018, and the code by those of its module.
    pub fn follow_in_code(
        &self,
        place: &Place,
        parts: &[String],
        is_global: bool,
        kinds: u8,
    ) -> Vec<Found> {
        let is_word = |it: &String| matches!(it.as_str(), "crate" | "self" | "super");
        let is_plain = is_global || parts.first().is_none_or(is_word);
        if is_plain || place.file.edition != Edition::Edition2015 {
            return self.follow(place, parts, is_global, kinds);
        }
        let own = [&["self".to_string()], parts].concat();
        let found = self.follow(place, &own, false, kinds);
        if !found.is_empty() {
            return found;
        }
        vec![Found {
            target: Target::Other(format!("::{}", parts.join("::"))),
            by: By::Own,
            conditions: Vec::new(),
        }]
    }

    /// What a star over the path brings the module at `place` by `name`. That over an enum has its
    /// variants.
    pub fn follow_star(
        &self,
        place: &Place,
        (parts, is_global): (&[String], bool),
        (name, kinds): (&str, u8),
    ) -> Vec<Found> {
        let types = self.follow(place, parts, is_global, TYPE);
        let types = types.iter().filter(|it| it.target.item().is_some());
        let types: Vec<String> = types.map(|it| it.target.key()).collect();
        let whole = [parts, &[name.to_string()]].concat();
        let mut found = self.follow(place, &whole, is_global, kinds);
        // `Kind::open` goes with its type.
        found.retain(|it| !types.contains(&it.target.key()));
        found
    }

    /// What the path means for another crate that gets it from a macro of the crate of `root`.
    pub fn follow_from_outside(&self, root: &Place, parts: &[String]) -> Vec<Found> {
        let outside = root.outside();
        self.solve(|solver| solver.walk(root, (parts, false), u8::MAX, &outside))
    }

    /// What `pub use` of the path in the module at `place` can show others. The modules on the way can
    /// be private, and what the last one has must be open to all.
    pub fn follow_for_all(&self, place: &Place, parts: &[String], is_global: bool) -> Vec<Found> {
        let Some((name, above)) = parts.split_last().filter(|(_, it)| !it.is_empty()) else {
            return self.follow(place, parts, is_global, u8::MAX);
        };
        let modules = self.follow(place, above, is_global, TYPE);
        let found = modules.into_iter().flat_map(|it| match &it.target {
            Target::Module(module) => {
                let mut shown = self.shown(module, name);
                for one in &mut shown {
                    one.conditions.extend(it.conditions.iter().cloned());
                }
                shown
            }
            _ => self.follow(place, parts, is_global, u8::MAX),
        });
        found.collect()
    }

    /// What the module shows other crates by that name.
    pub fn shown(&self, place: &Place, name: &str) -> Vec<Found> {
        let outside = place.outside();
        self.solve(|solver| solver.ask(place, (name, u8::MAX), &outside))
    }

    /// Whether the module can call methods of the trait with that key, by whatever name it has it.
    pub fn has_trait(&self, place: &Place, name: &str, key: &str) -> bool {
        !self.traits_there(place, name, key).is_empty()
    }

    /// The ways by which it can do so, each with the builds that it is there for.
    pub fn traits_there(&self, place: &Place, name: &str, key: &str) -> Vec<Found> {
        // `use std::io::Write as _;` in the module above goes on by a star.
        let mut all = self.lookup(place, name, TYPE);
        all.extend(self.lookup(place, "_", TYPE));
        for it in place.scope().uses.iter().filter(|it| it.local.is_some()) {
            let own = self.follow(place, &it.parts, it.is_global, TYPE);
            all.extend(own.into_iter().map(|mut one| {
                one.conditions.extend(conditions(&it.attributes).cloned());
                one
            }));
        }
        all.retain(|it| it.target.key() == key);
        all
    }

    /// Whether code in `from` can use what is declared with `visibility` in `place`.
    pub fn is_open(&self, visibility: Option<&str>, place: &Place, from: &Place) -> bool {
        let is_own = place.krate() == from.krate();
        let module = place.module();
        let below = |module: &[String]| is_own && from.module().starts_with(module);
        let inside = visibility.map(|it| it.trim_start_matches("pub").trim());
        match inside.map(|it| it.trim_matches(['(', ')'])) {
            Some("") => true,
            Some("crate" | "in crate") => is_own,
            None => below(module),
            // `pub(super)`, `pub(in super::super)` and `pub(in crate::net)`
            Some(path) => {
                let path = path.trim_start_matches("in ");
                let mut path = path.split("::").map(str::trim).peekable();
                let mut around = module.to_vec();
                while let Some(up) = path.next_if(|it| matches!(*it, "self" | "super")) {
                    if up == "super" {
                        around.pop();
                    }
                }
                // Without any of these it goes from the root on.
                if path.next_if_eq(&"crate").is_some() || around == module && path.peek().is_some()
                {
                    around.clear();
                }
                around.extend(path.map(String::from));
                below(&around)
            }
        }
    }

    /// A macro with `#[macro_export]` in some module of the crate.
    pub(super) fn exported(&self, krate: &str, name: &str) -> Vec<Found> {
        let mut found = Vec::new();
        for owner in self.nodes() {
            let is_one = owner.identity == krate && owner.scope.start == 0;
            let text = self.text(&owner.file).filter(|_| is_one);
            if !text.is_some_and(|it| it.contains("macro_export") && it.contains(name)) {
                continue;
            }
            let places = self.top(owner).map_or(Vec::new(), |it| it.siblings());
            for place in places {
                let items = place.scope().items.iter().enumerate();
                let own = items.filter(|(_, it)| it.name == name && it.is_exported());
                found.extend(own.map(|(index, it)| Found {
                    target: Target::Item(place.clone(), index),
                    by: By::Own,
                    conditions: conditions(&it.attributes).cloned().collect(),
                }));
            }
        }
        found
    }

    /// The macro of `macro_rules!` that stands in front of the module at `place`, in one of those
    /// above it or in a module with `#[macro_use]`. There can be one for each kind of build.
    pub(super) fn macro_above(&self, place: &Place, name: &str) -> Vec<Found> {
        self.by_order(place, usize::MAX, name)
    }

    /// The same for the code at the place `at` of the module. The last one in front of it counts.
    pub fn by_order(&self, place: &Place, at: usize, name: &str) -> Vec<Found> {
        let module = place.module();
        let mut found: Vec<Found> = Vec::new();
        for end in (0..=module.len()).rev() {
            for above in self.places(place.krate(), &module[..end]) {
                let below = module.get(end);
                let items = above.scope().items.iter();
                let mut last = items.filter(|it| it.is_module && Some(&it.name) == below);
                // The new file gets its `mod x;` last.
                let end = last.next().map_or(usize::MAX, |it| it.span.start);
                let end = if below.is_none() && above.is(place) {
                    at
                } else {
                    end
                };
                self.macros_of(&above, name, (end, 0), &mut found);
            }
            if is_there_always(&found) {
                break;
            }
        }
        found
    }

    /// Whether `#[macro_use] mod item;` in the module at `place` brings the macro to what stands behind.
    pub fn brings_macro(&self, place: &Place, item: &Named, name: &str) -> bool {
        let is_shown = |it: &String| super::inside::name_of(it) == "macro_use";
        let below = [place.module(), std::slice::from_ref(&item.name)].concat();
        item.is_module && item.attributes.iter().any(is_shown) && {
            let mut modules = self.places(place.krate(), &below).into_iter();
            modules.any(|it| {
                let mut found = Vec::new();
                self.macros_of(&it, name, (usize::MAX, 1), &mut found);
                !found.is_empty()
            })
        }
    }

    /// The macros of the name that the module has in front of the place `end` for all that comes behind
    /// it.
    fn macros_of(
        &self,
        place: &Place,
        name: &str,
        (end, depth): (usize, usize),
        found: &mut Vec<Found>,
    ) {
        let items = place.scope().items.iter().enumerate();
        let mut before: Vec<_> = items.filter(|(_, it)| it.span.start < end).collect();
        // A later one hides those before it.
        before.reverse();
        for (index, item) in before {
            if is_there_always(found) {
                return;
            }
            // This one is there for the builds that none of the later ones has.
            let later = found.iter().map(|it| condition_of(&it.conditions));
            let left = later.fold(Condition::False, |all, it| all.or(&it)).not();
            let is_told = left != Condition::True && left.is_plain();
            let others = is_told.then(|| format!("#[cfg({left})]"));
            if item.name == name && item.is_by_order() {
                let own = conditions(&item.attributes).cloned();
                found.push(Found {
                    conditions: own.chain(others).collect(),
                    target: Target::Item(place.clone(), index),
                    by: By::Crate,
                });
                continue;
            }
            let is_shown = |it: &String| super::inside::name_of(it) == "macro_use";
            if !item.is_module || depth > 16 || !item.attributes.iter().any(is_shown) {
                continue;
            }
            let below = [place.module(), std::slice::from_ref(&item.name)].concat();
            for it in self.places(place.krate(), &below) {
                let mut inner = Vec::new();
                self.macros_of(&it, name, (usize::MAX, depth + 1), &mut inner);
                let around = conditions(&item.attributes).chain(it.conditions());
                let around: Vec<String> = around.chain(&others).cloned().collect();
                for one in &mut inner {
                    one.conditions.extend(around.iter().cloned());
                }
                found.append(&mut inner);
            }
        }
    }
}

/// Whether each build has one of them.
fn is_there_always(found: &[Found]) -> bool {
    let each = found.iter().map(|it| condition_of(&it.conditions));
    each.fold(Condition::False, |all, it| all.or(&it)) == Condition::True
}
