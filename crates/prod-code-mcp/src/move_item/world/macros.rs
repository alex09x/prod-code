/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a macro of the checkout writes. The names there are those of whoever calls it: `HashMap` in
//! `macro_rules! map { () => { HashMap::new() } }`.

use super::{Found, Leaf, MACRO, Place, Target, World};
use crate::move_item::needs::{Around, Member, Names, Role, Used, names};
use crate::move_item::rust_syntax::{Condition, Unwrapped, condition_of, unwrapped};
use ra_ap_syntax::AstNode;
use std::collections::BTreeSet;

/// The code that a macro writes where it is called.
pub(in crate::move_item) struct InMacro {
    /// Its names, each at the place of the call.
    pub used: Vec<Used>,
    pub members: Vec<Member>,
    /// The fields that it reads.
    pub fields: BTreeSet<String>,
}

/// How deep macros are looked into that call each other.
const MOST_DEPTH: usize = 3;

/// How many calls in the bodies of macros are looked at for one call. A macro can call itself.
const MOST_CALLS: usize = 64;

impl World<'_> {
    /// The code that the macros write which the code of `names` calls in the module at `place`.
    pub fn in_macros(&self, place: &Place, names: &Names) -> Vec<InMacro> {
        let calls = names.used.iter().chain(&names.by_import);
        let calls = calls.filter(|it| it.is_called(names));
        calls.flat_map(|it| self.written_by(place, it)).collect()
    }

    /// The same for the macro of one `call`.
    pub fn written_by(&self, place: &Place, call: &Used) -> Vec<InMacro> {
        let mut found = Vec::new();
        self.written(place, call, (call, 0), &mut found);
        found
    }

    /// The names of the macros that the one of a `call` calls, and of those that these do, each with the
    /// builds in which it does so. Whoever calls it has to have them.
    pub fn called_by(&self, place: &Place, call: &Used) -> Vec<(String, Vec<String>)> {
        let mut found: Vec<(String, Vec<String>)> = Vec::new();
        let mut next: Vec<(Place, Used, Vec<String>)> = Vec::new();
        next.push((place.clone(), call.clone(), Vec::new()));
        while let Some((place, call, known)) = next.pop() {
            let targets = match call.parts.as_slice() {
                [name] if !call.is_global => self.lookup(&place, name, MACRO),
                parts => self.follow_in_code(&place, parts, call.is_global, MACRO),
            };
            for it in targets {
                let (Target::Item(home, _), Some(body)) = (&it.target, it.target.body()) else {
                    continue;
                };
                let own = body.names.used.iter();
                let own = own.filter(|it| it.is_called(&body.names));
                for one in own.filter(|it| !it.is_global && it.parts.len() == 1) {
                    let when = [&known, &it.conditions, &one.around.conditions].map(|it| &it[..]);
                    let when = (one.parts[0].clone(), when.concat());
                    if !found.contains(&when) && found.len() < MOST_CALLS {
                        next.push((home.clone(), one.clone(), when.1.clone()));
                        found.push(when);
                    }
                }
            }
        }
        found
    }

    /// The modules that call the macro which ends at `end` in the file of `place`.
    pub fn callers_of(&self, place: &Place, end: usize) -> Vec<Place> {
        let own = place.siblings().into_iter().find_map(|it| {
            let mut items = it.scope().items.iter();
            let item = items.find(|it| it.kinds == MACRO && it.span.end == end)?;
            Some(item.name.clone())
        });
        let Some(name) = own else {
            return Vec::new();
        };
        let sign = format!("{name}!");
        let nodes = self.nodes().filter(|it| it.scope.start == 0);
        let nodes = nodes.filter(|it| it.identity == place.krate());
        let mut found: Vec<Place> = Vec::new();
        for owner in nodes {
            if !self.text(&owner.file).is_some_and(|it| it.contains(&sign)) {
                continue;
            }
            let Some(top) = self.top(owner) else { continue };
            let (modules, file) = (top.siblings(), top.file.clone());
            let tree = unwrapped(&file.text, file.edition).tree;
            let code = names(tree.syntax(), &|_| false);
            let calls = code.used.iter().filter(|it| it.is_called(&code));
            for call in calls.filter(|it| it.parts.last() == Some(&name)) {
                let Some(at) = super::module_at(&modules, call.places[0]) else {
                    continue;
                };
                let leads = self.follow_in_code(at, &call.parts, call.is_global, MACRO);
                let is_it = leads.iter().any(|it| match &it.target {
                    Target::Item(home, index) => {
                        let is_file = home.file.owner.file == place.file.owner.file;
                        is_file && home.scope().items[*index].span.end == end
                    }
                    _ => false,
                });
                if is_it && !found.iter().any(|it| it.is(at)) {
                    found.push(at.clone());
                }
            }
        }
        found
    }

    /// The macros of a crate in whose code something `is_wanted`.
    pub fn macros_with(&self, krate: &str, is_wanted: impl Fn(&Names) -> bool) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let nodes = self.nodes().filter(|it| it.scope.start == 0);
        for owner in nodes.filter(|it| it.identity == krate) {
            let text = self.text(&owner.file);
            if !text.is_some_and(|it| it.contains("macro_rules!")) {
                continue;
            }
            let Some(file) = self.file(owner) else {
                continue;
            };
            let items = file.scopes.iter().flat_map(|it| &it.items);
            let own = items.filter(|it| {
                let body = file.bodies().get(&it.span.end);
                it.kinds == MACRO && body.is_some_and(|it| is_wanted(&it.names))
            });
            found.extend(own.map(|it| it.name.clone()));
        }
        found
    }

    /// The imports that the macro of a `call` writes into the module at `place`, each with the place in
    /// whose crate `$crate` leads.
    pub(super) fn uses_by<'t>(
        &self,
        found: &'t [Found],
    ) -> impl Iterator<Item = (Leaf, Option<Place>)> + 't {
        found.iter().flat_map(|it| {
            let Target::Item(home, _) = &it.target else {
                return Vec::new();
            };
            let uses = it.target.body().into_iter().flat_map(|it| &it.uses);
            let uses =
                uses.map(|(leaf, is_of_macro)| (leaf.clone(), is_of_macro.then(|| home.clone())));
            uses.collect::<Vec<_>>()
        })
    }

    /// Whether the macro of the path can write a trait. Nobody here knows that of another crate.
    pub(super) fn can_write_traits(&self, place: &Place, path: (&[String], bool)) -> bool {
        let found = self.follow_in_code(place, path.0, path.1, MACRO);
        found.iter().any(|it| match &it.target {
            Target::Item(home, index) => {
                let span = home.scope().items[*index].span.clone();
                home.file.text[span].contains("trait ")
            }
            _ => true,
        })
    }

    /// For which builds the macro of the path writes what it gets, where all of that is known. One for
    /// some builds can drop it, and that for the others not.
    pub fn given_to(&self, place: &Place, path: (&[String], bool)) -> Option<Condition> {
        let found = self.follow_in_code(place, path.0, path.1, MACRO);
        let each = found.iter().map(|it| {
            let body = it.target.body()?;
            let own = condition_of(&it.conditions);
            Some(match body.is_empty {
                true => Condition::False,
                false => own.and(&condition_of(body.given.as_ref()?)),
            })
        });
        let each: Option<Vec<Condition>> = each.collect();
        let mut each = each?.into_iter();
        let first = each.next()?;
        Some(each.fold(first, |all, it| all.or(&it)))
    }

    /// The `conditions` of code in a crate with `#[cfg(feature = "net")]` in the place of `cfg_net!`, when
    /// the checkout has that macro and it hands on what it gets.
    pub fn told(&self, krate: &str, conditions: Vec<String>) -> Vec<String> {
        self.graph.told(krate, conditions)
    }

    /// The names in the code of a file with what the macros around them say: `cfg_net! { fn a() { b() } }`.
    pub fn with_blocks(&self, krate: &str, view: &Unwrapped, mut code: Names) -> Names {
        let own = |at: usize| self.told(krate, view.conditions_at(at));
        for it in &mut code.used {
            it.around.conditions.extend(own(it.places[0]));
        }
        for it in &mut code.members {
            it.around.conditions.extend(own(it.at));
        }
        code
    }

    /// The calls of other macros that the one of a `call` makes at its place, and those that these do.
    pub fn inner_calls(&self, place: &Place, call: &Used) -> Vec<Used> {
        let all = self.called_by(place, call).into_iter();
        let all = all.map(|(name, conditions)| {
            let mut around = call.around.clone();
            around.conditions.extend(conditions);
            Used {
                parts: vec![name],
                is_global: false,
                places: call.places[..1].to_vec(),
                kinds: MACRO,
                last: MACRO,
                imported: 0,
                around,
                ..call.clone()
            }
        });
        all.collect()
    }

    /// These macros with the ones in the crate that call them, and so on.
    pub fn callers_too(&self, krate: &str, mut macros: BTreeSet<String>) -> BTreeSet<String> {
        while !macros.is_empty() {
            let more = self.macros_with(krate, |body| {
                let mut calls = body.used.iter().filter(|it| it.parts.len() == 1);
                calls.any(|it| it.is_called(body) && macros.contains(&it.parts[0]))
            });
            let known = macros.len();
            macros.extend(more);
            if macros.len() == known {
                break;
            }
        }
        macros
    }

    /// The conditions of the call in the module at `place` whose macro always makes an item `name`.
    pub(super) fn made_by_call(&self, place: &Place, name: &str) -> Option<Vec<String>> {
        place.scope().calls.iter().find_map(|call| {
            let path = (call.parts.as_slice(), call.is_global);
            let found = self.follow_in_code(place, path.0, path.1, MACRO);
            let mut bodies = found.iter().filter_map(|it| it.target.body());
            let is_it = bodies.any(|it| it.items.iter().any(|(it, _)| it == name));
            is_it.then(|| call.conditions.clone())
        })
    }

    fn written(
        &self,
        place: &Place,
        call: &Used,
        (outer, depth): (&Used, usize),
        found: &mut Vec<InMacro>,
    ) {
        let targets = match call.parts.as_slice() {
            [name] if !call.is_global => self.lookup(place, name, MACRO),
            parts => self.follow_in_code(place, parts, call.is_global, MACRO),
        };
        for Found { target, .. } in targets {
            let (Target::Item(home, _), Some(body)) = (&target, target.body()) else {
                continue;
            };
            let body = &body.names;
            let at = outer.places[0];
            let used = body.used.iter().filter(|it| !it.is_called(body));
            let around = |inner: &Around| {
                let mut around = outer.around.clone();
                around.conditions.extend(inner.conditions.iter().cloned());
                around
            };
            let used = used.map(|it| Used {
                places: vec![at; it.parts.len()],
                around: around(&it.around),
                depth: outer.depth,
                role: match it.is_named(&home.file.text) {
                    true => Role::Plain,
                    false => it.role,
                },
                ..it.clone()
            });
            let members = body.members.iter().map(|it| Member {
                at,
                around: around(&it.around),
                ..it.clone()
            });
            found.push(InMacro {
                used: used.collect(),
                members: members.collect(),
                fields: body.fields.clone(),
            });
            // One macro calls another one, which its own module knows.
            let inner = body.used.iter().filter(|it| it.is_called(body));
            for it in inner.filter(|_| depth < MOST_DEPTH) {
                self.written(home, it, (outer, depth + 1), found);
            }
        }
    }
}
