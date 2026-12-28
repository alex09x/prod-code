/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The names of the new parent that have to do with the module when it arrives there.

use crate::move_item::needs::{Role, names, without};
use crate::move_item::ownership::{Graph, Owner};
use crate::move_item::rust_syntax::unwrapped;
use crate::move_item::world::{Place, TYPE, Target, Use, World, conditions, module_at};
use anyhow::Result;
use ra_ap_syntax::{AstNode, Edition};
use std::collections::{BTreeMap, BTreeSet};

/// Where the file of the module `parent` has an import of the module `old`, which it declares itself
/// from now on. An error when it has something else by that name.
pub(crate) fn arriving_imports(
    graph: &Graph,
    (old, parent): (&Owner, &Owner),
) -> Result<BTreeSet<usize>> {
    let world = World::new(graph, BTreeMap::new(), &[]);
    let name = old.module.segments.last().map_or("", String::as_str);
    let module = world.places(&old.identity, &old.module.segments);
    let module: BTreeSet<String> = module
        .into_iter()
        .map(|it| Target::Module(it).key())
        .collect();
    let mut found = BTreeSet::new();
    let places = world.places(&parent.identity, &parent.module.segments);
    let own = |it: &&Place| it.file.owner.file == parent.file;
    for place in places.iter().filter(own) {
        let is_always = |attributes: &[String]| conditions(attributes).next().is_none();
        let items = place.scope().items.iter();
        let mut items = items.filter(|it| it.name == name && it.kinds & TYPE != 0);
        // Another module of the name is told of where that gets its declaration.
        let mut is_taken = items.any(|it| !it.is_module && is_always(&it.attributes));
        let uses = place.scope().uses.iter();
        for it in uses.filter(|it| it.local.as_deref() == Some(name)) {
            let leads = |it: &Use, kinds: u8| {
                let found = world.follow(place, &it.parts, it.is_global, kinds);
                found.into_iter().map(|it| it.target).collect::<Vec<_>>()
            };
            let types = leads(it, TYPE);
            let is_it = |it: &Target| module.contains(&it.key());
            if !types.is_empty() && types.iter().all(is_it) {
                // `use a::b;` can bring a function as well, which goes on being there.
                let is_alone = leads(it, u8::MAX).iter().all(is_it);
                found.extend(is_alone.then_some(it.leaf.start));
                continue;
            }
            // Of what another crate has nobody here knows whether it is a function, unless the code says
            // so: `fmt::Result`.
            let is_known = |it: &Target| {
                !is_it(it) && (!matches!(it, Target::Other(_)) || is_module(place, name))
            };
            is_taken |= is_always(&it.attributes) && types.iter().any(is_known);
        }
        anyhow::ensure!(
            !is_taken,
            "{} has something else called `{name}`, so it cannot have a module of that name; nothing \
             was written",
            parent.module.absolute()
        );
    }
    Ok(found)
}

/// Whether the code of the module has a path that begins with the name.
fn is_module(place: &Place, name: &str) -> bool {
    let tree = unwrapped(&place.file.text, place.file.edition).tree;
    let used = names(tree.syntax(), &|_| false).used;
    let modules = place.siblings();
    used.iter().any(|it| {
        let is_head = it.parts.len() > 1 && !it.is_global && it.parts[0] == name;
        let at = module_at(&modules, it.places[0]);
        is_head && it.role != Role::Import && at.is_some_and(|it| it.is(place))
    })
}

/// `text` without the part of an import that starts at `at`.
pub(crate) fn without_import(text: &str, at: usize, edition: Edition) -> String {
    let found = without(text, at, edition);
    found.map_or(text.to_string(), |(text, _)| text)
}
