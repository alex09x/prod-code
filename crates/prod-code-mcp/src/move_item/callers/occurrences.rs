/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The places in a file that name an item.

use super::Callers;
use super::in_macros::in_macros;
use crate::move_item::needs::{Around, Names, Role, Star, names};
use crate::move_item::rust_syntax::{is_never, unwrapped};
use crate::move_item::world::{Found, Place, Scope, TYPE, Target, Use, World, scopes};
use ra_ap_syntax::AstNode;
use std::collections::BTreeSet;

/// A path in a file that leads to the item.
#[derive(Clone)]
pub(in crate::move_item) struct Occurrence {
    /// The module that it stands in, by its index in the file.
    pub scope: usize,
    /// The path down to the item, `a::b::take`.
    pub parts: Vec<String>,
    pub is_global: bool,
    /// The place of its first name, and that of the item.
    pub start: usize,
    pub at: usize,
    pub kinds: u8,
    pub role: Role,
    /// It names the item in the module that declares it.
    pub is_direct: bool,
    /// Nobody can write there: it is an import in what a macro gets, or a star.
    pub is_fixed: bool,
    /// `$crate::take` in a macro that other crates have.
    pub is_for_others: bool,
    /// The conditions of each way by which it leads there, with those of the code around it. One build
    /// can have the item by an import and another one by a star.
    pub ways: Vec<Vec<String>>,
    /// It is in a `pub use`.
    pub is_shown: bool,
    /// An import in a block has the first part of the path.
    pub is_by_import: bool,
    /// The star of a block that brings the name.
    pub star: Option<ByStar>,
    /// `five!()` in the body of a macro. Whoever calls that one has to have `five`.
    pub is_in_rules: bool,
    /// `a::take` in a macro that has `use $crate::a;`.
    pub is_by_crate: bool,
    /// Where its import starts, when that stands in the tokens of a macro.
    pub statement: Option<usize>,
}

/// `take` by a `use crate::a::*;` in a block.
#[derive(Clone, Debug)]
pub(in crate::move_item) struct ByStar {
    /// The number of the star in the file, and the place behind its statement.
    pub number: usize,
    pub end: usize,
    /// The conditions of its block, and its own.
    pub conditions: Vec<String>,
    pub own: Vec<String>,
    /// `crate::a::take`
    pub parts: Vec<String>,
    pub is_global: bool,
}

impl Occurrence {
    /// Whether it is the name alone, which the module has from somewhere.
    pub fn is_bare(&self) -> bool {
        self.parts.len() == 1 && self.role != Role::Import && !self.is_in_rules
    }
}

/// A path that can be one to the item.
pub(super) struct Path {
    pub parts: Vec<String>,
    pub places: Vec<usize>,
    pub is_global: bool,
    pub kinds: u8,
    pub role: Role,
    /// The number of its parts that an import in a block has.
    pub imported: usize,
    pub around: Around,
    pub is_fixed: bool,
    pub is_for_others: bool,
    pub is_in_rules: bool,
    pub is_by_crate: bool,
    pub statement: Option<usize>,
}

/// The stars around the name that bring something by it, and what each leads to. The nearest one that
/// has the name counts, and further ones for the builds without that.
pub(in crate::move_item) fn by_star(
    world: &World,
    place: &Place,
    (around, stars): (&Around, &[Star]),
    (name, kinds): (&str, u8),
) -> Vec<(ByStar, Vec<Found>)> {
    let mut all = Vec::new();
    for number in &around.stars {
        let star = &stars[*number];
        let parts = [star.parts.as_slice(), &[name.to_string()]].concat();
        let path = (star.parts.as_slice(), star.is_global);
        let mut leads = world.follow_star(place, path, (name, kinds));
        for it in &mut leads {
            it.conditions.extend(star.own.iter().cloned());
        }
        let mut known = leads.iter();
        if !known.any(|it| !matches!(it.target, Target::Other(_))) {
            continue;
        }
        let found = ByStar {
            number: *number,
            end: star.end,
            conditions: star.conditions.clone(),
            own: star.own.clone(),
            is_global: star.is_global,
            parts,
        };
        all.push((found, leads));
        if star.own.is_empty() {
            break;
        }
    }
    all
}

/// The name alone in what a macro writes, at the places where the file calls it. The macro stands in
/// a module that has the item, and so does the one of the call.
fn written(
    before: &World,
    modules: &[Place],
    (code, spans): (&Names, &[Scope]),
    name: &str,
) -> Vec<Path> {
    let mut found = Vec::new();
    for call in code.used.iter().filter(|it| it.is_called(code)) {
        let around = spans.iter().filter(|it| it.span.contains(&call.places[0]));
        let scope = around.min_by_key(|it| it.span.len());
        let place = scope.and_then(|scope| modules.iter().find(|it| it.module() == scope.module));
        let written = place.map(|it| before.written_by(it, call));
        let used = written.into_iter().flatten().flat_map(|it| it.used);
        let own = used.filter(|it| it.parts.len() == 1 && it.parts[0] == name);
        found.extend(own.map(|it| Path {
            parts: it.parts,
            places: it.places,
            is_global: it.is_global,
            kinds: it.kinds,
            role: Role::Tokens,
            imported: 0,
            around: it.around,
            is_fixed: true,
            is_for_others: false,
            is_in_rules: false,
            is_by_crate: false,
            statement: None,
        }));
    }
    found
}

/// What the search for an item has to know about it.
pub(in crate::move_item) struct Wanted<'w> {
    pub name: &'w str,
    /// It can stand alone in a pattern.
    pub is_constant: bool,
    /// What the world before the move calls it.
    pub keys: BTreeSet<String>,
}

/// The places in `text` that name the item in the world before the move, and those that have its name
/// for something else. `modules` are those of the file.
pub(in crate::move_item) fn occurrences(
    before: &World,
    (text, modules): (&str, &[Place]),
    wanted: &Wanted,
) -> (Vec<Occurrence>, BTreeSet<usize>) {
    let Some(first) = modules.first() else {
        return Default::default();
    };
    let (name, was) = (wanted.name, &wanted.keys);
    let view = unwrapped(text, first.file.edition);
    let tree = &view.tree;
    let spans = scopes(text, first.module(), first.file.edition);
    let of = |at: usize| {
        let around = spans.iter().enumerate();
        let around = around.filter(|(_, it)| it.span.contains(&at));
        around.min_by_key(|(_, it)| it.span.len())
    };
    // Which of the names alone in a pattern are constants only the module can say, and one of the
    // name of the item is all that matters here.
    let is_constant = |it: &str| wanted.is_constant && it == name;
    let used = names(tree.syntax(), &is_constant);
    let written = written(before, modules, (&used, &spans), name);
    let stars = used.stars;
    let mut all: Vec<Path> = used
        .used
        .into_iter()
        .chain(used.by_import)
        .map(|it| Path {
            parts: it.parts,
            places: it.places,
            is_global: it.is_global,
            kinds: it.kinds,
            role: it.role,
            imported: it.imported,
            around: it.around,
            is_fixed: false,
            is_for_others: false,
            is_in_rules: false,
            is_by_crate: false,
            statement: None,
        })
        .collect();
    all.extend(in_macros(tree.syntax(), name));
    all.extend(written);
    let module_of = |key: &String| key.rsplit_once("::").map(|(it, _)| format!("{it}::"));
    let old: BTreeSet<String> = was.iter().filter_map(module_of).collect();
    let (mut found, mut others) = (Vec::new(), BTreeSet::new());
    for used in all {
        for (index, part) in used.parts.iter().enumerate().skip(used.imported) {
            let at = used.places[index];
            if part != name {
                continue;
            }
            let Some((scope, around)): Option<(usize, &Scope)> = of(at) else {
                continue;
            };
            let same = modules.get(scope).filter(|it| it.module() == around.module);
            let place = same.or_else(|| modules.iter().find(|it| it.module() == around.module));
            let Some(place) = place else { continue };
            let parts = &used.parts[..=index];
            let kinds = match index {
                0 if used.parts.len() == 1 => used.kinds,
                _ if index + 1 < used.parts.len() => TYPE,
                _ => u8::MAX,
            };
            let is_import = used.role == Role::Import || used.imported > 0;
            let follow = |parts: &[String], kinds: u8| match is_import {
                true => before.follow(place, parts, used.is_global, kinds),
                false => before.follow_in_code(place, parts, used.is_global, kinds),
            };
            let is_alone = index == 0 && !is_import && !used.is_global;
            let how = (&used.around, stars.as_slice());
            let mut stars = match is_alone {
                true => by_star(before, place, how, (name, kinds)),
                false => Vec::new(),
            };
            let is_it = |(_, leads): &(ByStar, Vec<Found>)| {
                let mut leads = leads.iter();
                leads.any(|it| was.contains(&it.target.key()))
            };
            let star = stars.iter().position(is_it).unwrap_or(0);
            let star = (star < stars.len()).then(|| stars.swap_remove(star));
            let (star, leads) = match star {
                Some((star, leads)) => (Some(star), leads),
                None => (None, follow(parts, kinds)),
            };
            let mut own = leads.iter().filter(|it| was.contains(&it.target.key()));
            let Some(first) = own.next() else {
                others.extend((!leads.is_empty()).then_some(at));
                continue;
            };
            // `cfg_if!` can have something to say for them as well.
            let mut around_it = used.around.conditions.clone();
            around_it.extend(view.conditions_at(at));
            // In one of the builds it is there without them.
            let all: Vec<&Found> = std::iter::once(first).chain(own).collect();
            let mut ways: Vec<Vec<String>> = Vec::new();
            for it in &all {
                let is_always = all.iter().any(|it| it.conditions.is_empty());
                let own = if is_always {
                    &[]
                } else {
                    it.conditions.as_slice()
                };
                let way = [own, &around_it].concat();
                if !ways.contains(&way) && !is_never(&way) {
                    ways.push(way);
                }
            }
            let above = match index {
                0 => Vec::new(),
                _ => follow(&parts[..index], TYPE),
            };
            let is_old = |it: &Target| matches!(it, Target::Module(_)) && old.contains(&it.key());
            // `use slow as imp;` in one build and `use fast as imp;` in another one.
            let is_split = above.iter().any(|it| is_old(&it.target))
                && above.iter().any(|it| !is_old(&it.target));
            // `mod imp` has the item by a star in one build, and one of its own in another.
            let is_other = |it: &Found| {
                let is_known = !matches!(it.target, Target::Other(_));
                is_known && !was.contains(&it.target.key()) && !it.conditions.is_empty()
            };
            let is_split = is_split || (index > 0 && leads.iter().any(is_other));
            let is_shown = |it: &Use| it.span.contains(&at) && it.is_public();
            found.push(Occurrence {
                scope,
                parts: parts.to_vec(),
                is_global: used.is_global,
                start: used.places[0],
                at,
                kinds,
                role: used.role,
                is_direct: above.iter().any(|it| is_old(&it.target)),
                is_fixed: used.is_fixed || is_split,
                is_for_others: used.is_for_others,
                ways,
                is_shown: used.role == Role::Import && around.uses.iter().any(is_shown),
                is_by_import: used.imported > 0,
                star,
                is_in_rules: used.is_in_rules,
                is_by_crate: used.is_by_crate,
                statement: used.statement,
            });
        }
    }
    (found, others)
}

impl Callers<'_> {
    /// Whether every crate can name the item by its new path.
    pub(super) fn is_open_to_all(&self, after: &World) -> bool {
        let owner = &self.to[0];
        let module = owner.module.segments.iter().cloned();
        let parts: Vec<String> = ["crate".to_string()]
            .into_iter()
            .chain(module)
            .chain([self.name.to_string()])
            .collect();
        self.leads_others(after, &owner.identity, &parts)
    }

    /// Whether the path in a macro of the crate `krate` led other crates to the item before the move.
    pub(super) fn led_others(&self, krate: &str, parts: &[String]) -> bool {
        let was = self.was();
        let mut roots = self.before.places(krate, &[]).into_iter();
        roots.any(|root| {
            let is_library = root.file.owner.kind == "lib";
            let found = self.before.follow_from_outside(&root, parts);
            is_library && found.iter().any(|it| was.contains(&it.target.key()))
        })
    }

    /// The same after it.
    pub(super) fn leads_others(&self, after: &World, krate: &str, parts: &[String]) -> bool {
        let is = self.is();
        let mut roots = after.places(krate, &[]).into_iter();
        roots.any(|root| {
            let found = after.follow_from_outside(&root, parts);
            found.iter().any(|it| is.contains(&it.target.key()))
        })
    }
}
