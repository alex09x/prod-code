/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The macros of `macro_rules!` that code has by their places: those behind `#[macro_use] mod macros;`
//! have what that module declares.

use super::paths::Paths;
use super::reach::modules;
use crate::move_item::execute::{Job, Written};
use crate::move_item::needs::names;
use crate::move_item::rust_syntax::{behind_docs, item_at_start, line_start, unwrapped};
use crate::move_item::world::{Found, MACRO, Named, Place, Target, World, module_at};
use ra_ap_syntax::AstNode;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

type Texts = BTreeMap<PathBuf, String>;

/// The names of the macros that the files of the module declare, and of those in the crate that call
/// them.
pub(super) fn macros(job: &Job, before: &World) -> BTreeSet<String> {
    let moved = job.plan.later.iter().flat_map(|it| it.moved.values());
    let places = moved.flat_map(|it| modules(before, it));
    let own = places.flat_map(|it| {
        let items = it.scope().items.iter().filter(|it| it.is_by_order());
        items.map(|it| it.name.clone()).collect::<Vec<_>>()
    });
    let own: BTreeSet<String> = own.collect();
    let crates = job.plan.from.iter();
    let all = crates.flat_map(|it| before.callers_too(&it.identity, own.clone()));
    all.collect()
}

/// What the macro `name` is for the module at `was` before the move, and for the one at `is` after it.
fn both_ways(
    paths: &Paths,
    (before, was): (&World, &Place),
    (after, is): (&World, &Place),
    name: &str,
) -> [BTreeSet<String>; 2] {
    let known = before.lookup(was, name, MACRO).into_iter();
    let left = after.lookup(is, name, MACRO).into_iter();
    [
        known.map(|it| paths.key(&it.target.numbered())).collect(),
        left.map(|it| it.target.numbered()).collect(),
    ]
}

/// Lets `mod b;` stand behind the macros of its new parents that the module has by their places, when it
/// does not have them where the line is.
pub(super) fn behind(job: &Job, written: &mut Written) {
    let paths = Paths::of(job);
    let (before, after) = (job.plan.before(), job.plan.after(&written.texts));
    let above = |it: &Found| match &it.target {
        Target::Item(home, _) => paths.is.starts_with(&paths.after(home.module())),
        _ => false,
    };
    let mut found = BTreeSet::new();
    for (new, file) in job.plan.later.iter().flat_map(|it| &it.moved) {
        let (own, now) = (modules(&before, file), modules(&after, new));
        let text = before.text(file).unwrap_or_default();
        let tree = unwrapped(&text, job.edition).tree;
        let code = names(tree.syntax(), &|_| false);
        for used in code.used.iter().filter(|it| it.is_called(&code)) {
            let Some(place) = module_at(&own, used.places[0]) else {
                continue;
            };
            let inner = before.called_by(place, used).into_iter().map(|(it, _)| it);
            let itself = (used.parts.len() == 1).then(|| used.parts[0].clone());
            for name in itself.into_iter().chain(inner) {
                let leads = before.lookup(place, &name, MACRO);
                let mut near = leads.iter().filter(|it| above(it));
                let is_near = near.any(|it| it.target.item().is_some_and(Named::is_by_order));
                let is_lost = now.get(place.index()).is_some_and(|is| {
                    let [known, left] = both_ways(&paths, (&before, place), (&after, is), &name);
                    known != left
                });
                if is_near && is_lost {
                    found.insert(name);
                }
            }
        }
    }
    written.macros = found.into_iter().collect();
    crate::move_item::macros::put_before(job, written);
}

fn has_sign(item: &Named) -> bool {
    let mut attributes = item.attributes.iter();
    attributes.any(|it| {
        it.trim_start_matches(['#', '[', ' '])
            .starts_with("macro_use")
    })
}

/// Gives the modules around the new place `#[macro_use]` when the module had it, and all who call its
/// macros go on having them by that. Others get an import of each one later.
pub(super) fn passed_on(job: &Job, written: &mut Written) {
    let before = job.plan.before();
    let parents = job.plan.from.iter();
    let parents = parents.flat_map(|it| before.places(&it.identity, &it.module.segments));
    let parents: Vec<Place> = parents.collect();
    let mut items = parents.iter().flat_map(|it| &it.scope().items);
    let is_shown = items.any(|it| it.is_module && it.name == job.name && has_sign(it));
    let own = macros(job, &before);
    if !is_shown || own.is_empty() || go_on(job, &written.texts, &own) {
        return;
    }
    let (mut texts, mut notes, mut names) = (written.texts.clone(), Vec::new(), own);
    let ways = job.plan.to.iter().map(|it| (it, &it.module.segments));
    let ways = ways.flat_map(|(to, path)| (0..path.len()).map(move |end| (to, path, end)));
    for (to, path, end) in ways {
        let after = job.plan.after(&texts);
        let mut places: BTreeMap<PathBuf, Vec<usize>> = BTreeMap::new();
        for parent in after.places(&to.identity, &path[..end]) {
            let items = parent.scope().items.iter();
            let own = items.filter(|it| it.is_module && it.name == path[end] && !has_sign(it));
            let file = parent.file.owner.file.clone();
            let all = places.entry(file).or_default();
            all.extend(own.map(|it| it.span.start));
        }
        for (file, mut all) in places.into_iter().filter(|(_, it)| !it.is_empty()) {
            all.sort();
            let mut text = after.text(&file).unwrap_or_default().to_string();
            for at in all.into_iter().rev() {
                text = with_sign(&text, at);
            }
            notes.push(format!(
                "{}: `mod {}` has `#[macro_use]` now: others call the macros of `{}`",
                job.called(&file),
                path[end],
                job.name
            ));
            texts.insert(file, text);
        }
        for it in after.places(&to.identity, &path[..=end]) {
            names.extend(brought(&after, &it, 0));
        }
    }
    if go_on(job, &texts, &names) {
        written.texts = texts;
        written.notes.extend(notes);
    }
}

/// `text` with `#[macro_use]` for the module whose attributes start at `at`.
fn with_sign(text: &str, at: usize) -> String {
    let at = item_at_start(text, at).map_or(at, |it| behind_docs(&it));
    let indent = &text[line_start(text, at)..at];
    let indent = if indent.trim().is_empty() { indent } else { "" };
    let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = text.to_string();
    out.insert_str(at, &format!("#[macro_use]{ending}{indent}"));
    out
}

/// The macros that `#[macro_use]` of the module at `place` gives to what stands behind it.
fn brought(world: &World, place: &Place, depth: usize) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for item in &place.scope().items {
        if item.is_by_order() {
            found.insert(item.name.clone());
        }
        if item.is_module && has_sign(item) && depth < 16 {
            let below = [place.module(), std::slice::from_ref(&item.name)].concat();
            for it in world.places(place.krate(), &below) {
                found.extend(brought(world, &it, depth + 1));
            }
        }
    }
    found
}

/// Whether each call of these macros in the crate means the same as before the move.
fn go_on(job: &Job, texts: &Texts, macros: &BTreeSet<String>) -> bool {
    let paths = Paths::of(job);
    let (before, after) = (job.plan.before(), job.plan.after(texts));
    let crates: BTreeSet<&str> = job.plan.to.iter().map(|it| it.identity.as_str()).collect();
    let calls = crates.iter();
    let calls = calls.flat_map(|it| before.callers_too(it, macros.clone()));
    let calls: BTreeSet<String> = calls.collect();
    let signs = macros.iter().chain(&calls).map(|it| format!("{it}!"));
    let signs: Vec<String> = signs.collect();
    let mut nodes = after.nodes().filter(|it| it.scope.start == 0);
    nodes.all(|owner| {
        let text = after.text(&owner.file).unwrap_or_default();
        let is_near = crates.contains(owner.identity.as_str());
        if !is_near || !signs.iter().any(|it| text.contains(it)) {
            return true;
        }
        let old = modules(&before, job.plan.was_at(&owner.file));
        let new = modules(&after, &owner.file);
        let tree = unwrapped(&text, owner.edition).tree;
        let code = names(tree.syntax(), &|_| false);
        let mut calls = code.used.iter().filter(|it| it.is_called(&code));
        calls.all(|used| {
            let is = module_at(&new, used.places[0]);
            let both = is.and_then(|is| Some((old.get(is.index())?, is)));
            let Some((was, is)) = both else { return true };
            let inner = before.called_by(was, used).into_iter().map(|(it, _)| it);
            let itself = (used.parts.len() == 1 && !used.is_global).then(|| used.parts[0].clone());
            let mut all = itself
                .into_iter()
                .chain(inner)
                .filter(|it| macros.contains(it));
            all.all(|name| {
                let [known, left] = both_ways(&paths, (&before, was), (&after, is), &name);
                known == left
            })
        })
    })
}
