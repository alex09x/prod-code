/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The imports in the blocks of functions that nothing goes by any more.

use crate::move_item::callers::occurrences::by_star;
use crate::move_item::needs::{Inner, Names, names};
use crate::move_item::rust_syntax::unwrapped;
use crate::move_item::world::{Place, TYPE, Target, World};
use ra_ap_syntax::{AstNode, Edition};
use std::collections::BTreeSet;
use std::path::Path;

/// A file in one of the two worlds.
struct View<'v> {
    world: &'v World<'v>,
    text: String,
    modules: Vec<Place>,
    names: Names,
}

impl<'v> View<'v> {
    fn new(world: &'v World<'v>, file: &Path, edition: Edition) -> Option<Self> {
        let owner = world.nodes_of(file).find(|it| it.scope.start == 0)?;
        let modules = world.top(owner)?.siblings();
        let text = modules.first()?.file.text.to_string();
        let tree = unwrapped(&text, edition).tree;
        Some(View {
            world,
            names: names(tree.syntax(), &|_| false),
            modules,
            text,
        })
    }

    fn module_at(&self, at: usize) -> Option<&Place> {
        let around = self.modules.iter();
        let around = around.filter(|it| it.scope().span.contains(&at));
        around.min_by_key(|it| it.scope().span.len())
    }

    /// The items that the paths behind the named import lead to first.
    fn behind(&self, one: &Inner) -> BTreeSet<&str> {
        let count = one.parts.len();
        let own = self.names.by_import.iter().filter(|it| {
            let is_near = one.block.contains(&it.places[0]);
            is_near && it.imported == count && it.parts.starts_with(&one.parts)
        });
        own.filter_map(|it| it.parts.get(count).map(String::as_str))
            .collect()
    }

    /// Whether the block has the name of the import alone, as the argument of a macro say.
    fn is_alone(&self, one: &Inner) -> bool {
        let Some(local) = &one.local else {
            return false;
        };
        let by_path = |at: usize| self.names.by_import.iter().any(|it| it.places[0] == at);
        let is_letter = |it: char| it.is_alphanumeric() || it == '_';
        self.names.by_block.iter().any(|at| {
            let behind = self.text[*at..].strip_prefix(local.as_str());
            let is_it = behind.is_some_and(|it| !it.starts_with(is_letter));
            one.block.contains(at) && is_it && !by_path(*at)
        })
    }

    /// Whether code goes by the star. With `is_told` the compiler has a word on that of this build.
    fn goes_by(&self, one: &Inner, is_told: bool) -> bool {
        let Some(number) = one.star else { return false };
        let is_open = |conditions: &[String]| {
            let is_other = |it: &&String| *it != "#[cfg(test)]" && !one.conditions.contains(it);
            !is_told || conditions.iter().any(|it| is_other(&it))
        };
        let stars = self.names.stars.as_slice();
        let used = self.names.used.iter().any(|it| {
            let is_near = it.around.stars.contains(&number) && is_open(&it.around.conditions);
            let place = self.module_at(it.places[0]).filter(|_| is_near);
            let how = (&it.around, stars);
            let found = place.map(|place| {
                let name = (it.parts[0].as_str(), it.kinds);
                by_star(self.world, place, how, name)
            });
            let mut found = found.into_iter().flatten();
            found.any(|(it, _)| it.number == number)
        });
        used || self.names.members.iter().any(|it| {
            let is_near = it.around.stars.contains(&number) && is_open(&it.around.conditions);
            let place = self.module_at(it.at).filter(|_| is_near);
            place.is_some_and(|place| self.has_function(place, one, &it.name))
        })
    }

    /// Whether the star brings a trait with that function.
    fn has_function(&self, place: &Place, one: &Inner, function: &str) -> bool {
        let modules = self.world.follow(place, &one.parts, one.is_global, TYPE);
        modules.iter().any(|it| {
            let Target::Module(module) = &it.target else {
                return matches!(it.target, Target::Other(_));
            };
            self.world.traits_in(module, place).iter().any(|name| {
                let found = self.world.lookup(module, name, TYPE);
                found.iter().any(|it| match it.target.item() {
                    Some(it) => it.members.iter().any(|(it, _)| it == function),
                    None => true,
                })
            })
        })
    }
}

/// The places of the imports in the blocks of `file` that only the item called `name` went by in the
/// first world. `was` are its paths there, and `told` the places that the compiler has told of. It
/// does not know the code of other builds.
pub(in super::super) fn spare_in_blocks(
    (file, edition): (&Path, Edition),
    (before, after): (&World, &World),
    (name, was): (&str, &BTreeSet<String>),
    told: &[usize],
) -> Vec<usize> {
    let (Some(before), Some(after)) = (
        View::new(before, file, edition),
        View::new(after, file, edition),
    ) else {
        return Vec::new();
    };
    let mut spare = Vec::new();
    for one in &after.names.inner {
        let is_told = told.iter().any(|at| {
            let same = after.names.inner.iter().filter(|it| it.block == one.block);
            let mut same = same.filter(|it| it.span.contains(at));
            one.span.contains(at) || (same.next().is_none() && is_statement(&after.text, one, *at))
        });
        let place = after.module_at(one.span.start);
        let around = place.map(|it| after.world.conditions_of(it));
        let mut conditions = around.iter().flatten().chain(&one.conditions);
        let is_unseen = conditions.any(|it| it != "#[cfg(test)]");
        if !is_told && !is_unseen {
            continue;
        }
        let mut own = before.names.inner.iter();
        let own = own.find(|it| it.parts == one.parts && it.local == one.local);
        let Some(own) = own else { continue };
        let is_item = match own.star {
            None => before.behind(own).contains(name),
            Some(_) => before.module_at(own.span.start).is_some_and(|place| {
                let path = (own.parts.as_slice(), own.is_global);
                let found = before.world.follow_star(place, path, (name, u8::MAX));
                found.iter().any(|it| was.contains(&it.target.key()))
            }),
        };
        let is_used = match one.star {
            None => !after.behind(one).is_empty() || after.is_alone(one),
            Some(_) => after.goes_by(one, is_told),
        };
        if is_item && !is_used {
            spare.push(one.span.start);
        }
    }
    spare
}

/// Whether the place is in the statement of the import, in front of its path.
fn is_statement(text: &str, one: &Inner, at: usize) -> bool {
    at < one.span.start && !text[at..one.span.start].contains([';', '{', '}'])
}
