/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The files around an item that moves, and which of their modules show it.

use super::Moved;
use crate::move_item::callers::keys;
use crate::move_item::ownership::Owner;
use crate::move_item::world::{Place, TYPE, Target, Use, World, is_condition};
use std::path::PathBuf;

/// A file as the move leaves it so far, and what it calls the two modules.
pub(super) struct Source {
    pub file: PathBuf,
    /// Its modules, that of the file first.
    pub places: Vec<Place>,
    pub from: String,
    pub to: String,
}

/// Whether a module has something else by the name of the item.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Taken {
    No,
    /// In some of the builds, or by an import of which nobody here knows what it brings.
    Perhaps,
    Surely,
}

pub(super) fn conditions(attributes: &[String]) -> impl Iterator<Item = &String> {
    attributes.iter().filter(|it| is_condition(it))
}

fn are_within(own: &[String], conditions: &[&String]) -> bool {
    own.iter().all(|it| conditions.contains(&it))
}

impl Moved<'_> {
    /// The files that show others what is in a module.
    pub(super) fn sources(&self, world: &World) -> Vec<Source> {
        let mut files: Vec<&Owner> = self.graph.nodes.iter().collect();
        files.retain(|it| it.scope.start == 0);
        files.sort_by(|one, other| one.file.cmp(&other.file));
        files.dedup_by(|one, other| one.file == other.file);
        let can_show = |it: &&Owner| {
            let text = world.text(&it.file);
            text.is_some_and(|it| it.contains("pub use") && it.contains('*'))
        };
        let files = files.into_iter().filter(can_show);
        files.filter_map(|it| self.source(world, it)).collect()
    }

    /// The file of `owner`. `None` for one of a crate that cannot name the two modules.
    pub(super) fn source(&self, world: &World, owner: &Owner) -> Option<Source> {
        let owners = self.graph.owners(&owner.file, None).ok()?;
        Some(Source {
            from: self.graph.caller_spelling(&owners, self.from).ok()?,
            to: self.graph.caller_spelling(&owners, self.to).ok()?,
            places: world.top(&owners[0])?.siblings(),
            file: owner.file.clone(),
        })
    }

    /// The item in its new place, as the file names it.
    pub(super) fn new_path(&self, source: &Source) -> String {
        format!("{}::{}", source.to, self.name)
    }

    /// Whether the module has another item of the name, or the item itself, in every build that has a
    /// star under the conditions `of_star`.
    pub(super) fn taken(
        &self,
        world: &World,
        (source, place): (&Source, &Place),
        of_star: &[&String],
    ) -> Taken {
        let sure = |attributes: &[String]| {
            let is_always = conditions(attributes).all(|it| of_star.contains(&it));
            if is_always {
                Taken::Surely
            } else {
                Taken::Perhaps
            }
        };
        let scope = place.scope();
        let items = scope.items.iter().filter(|it| it.name == self.name);
        let items = items.filter(|it| it.kinds & self.kinds != 0);
        let mut found: Vec<Taken> = items.map(|it| sure(&it.attributes)).collect();
        let uses = scope.uses.iter().filter(|it| {
            it.local.as_deref() == Some(self.name) && !it.path.is(&self.new_path(source))
        });
        found.extend(uses.map(|it| match kinds_of(world, place, it) {
            Some(kinds) if kinds & self.kinds == 0 => Taken::No,
            // `pub use shop_derive::Take;` can be the derive for the trait.
            None if self.kinds & TYPE != 0 => Taken::Perhaps,
            _ => sure(&it.attributes),
        }));
        match () {
            () if found.contains(&Taken::Surely) => Taken::Surely,
            () if found.contains(&Taken::Perhaps) => Taken::Perhaps,
            () => Taken::No,
        }
    }

    /// Whether the star is one of the module that the item leaves, by whatever name.
    pub fn leads_to_old(&self, world: &World, place: &Place, star: &Use) -> bool {
        let old = &self.from[0].module.segments;
        let found = world.follow(place, &star.parts, star.is_global, TYPE);
        found.iter().any(|it| match &it.target {
            Target::Module(it) => {
                it.module() == *old && self.from.iter().any(|own| own.identity == it.krate())
            }
            _ => false,
        })
    }

    /// Whether the module had an import of the item that others could not use, at least under these
    /// `conditions`. That hides what a star brings, so that nobody had it from there.
    pub fn was_hidden(&self, before: &World, place: &Place, conditions: &[&String]) -> bool {
        let mut places = before.places(place.krate(), place.module()).into_iter();
        let before = places.find(|it| it.file.owner.file == place.file.owner.file);
        before.is_some_and(|it| {
            it.scope().uses.iter().any(|it| {
                let own: Vec<String> = self::conditions(&it.attributes).cloned().collect();
                it.local.as_deref() == Some(self.name)
                    && !it.is_public()
                    && are_within(&own, conditions)
            })
        })
    }

    /// Whether the module shows the item from its new place already, at least under these
    /// `conditions`.
    pub fn shows(&self, world: &World, place: &Place, conditions: &[&String]) -> bool {
        let is = keys(self.to, self.name, self.is_module);
        // Without its own ones the item is not there.
        let all: Vec<&String> = conditions.iter().copied().chain(&self.conditions).collect();
        let found = match self.visibility.is_empty() {
            true => world.lookup(place, self.name, self.kinds),
            false => world.shown(place, self.name),
        };
        found
            .iter()
            .any(|it| is.contains(&it.target.key()) && are_within(&it.conditions, &all))
    }

    /// The module that the item leaves, when it can show the item to others.
    pub(super) fn old(&self, world: &World) -> Option<(Source, Place)> {
        let old = &self.from[0];
        let source = self.source(world, old)?;
        let place = source.places.iter();
        let place = place.clone().find(|it| it.module() == old.module.segments);
        let place = place.filter(|it| self.can_name(world, it))?.clone();
        Some((source, place))
    }

    /// Whether the code of a module can name the one that gets the item.
    pub fn can_name(&self, world: &World, place: &Place) -> bool {
        world.closed_to(&self.to[0], place).is_none()
    }
}

/// The kinds of names that an import brings, when that is something of a module here.
fn kinds_of(world: &World, place: &Place, import: &Use) -> Option<u8> {
    let found = world.follow(place, &import.parts, import.is_global, u8::MAX);
    let kinds = found.iter().filter_map(|it| match &it.target {
        Target::Module(_) => Some(TYPE),
        target => target.item().map(|it| it.kinds),
    });
    kinds.reduce(|one, other| one | other)
}
