/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a star in a block brings: `use super::*;` in a function.

use crate::move_item::needs::{Around, Star};
use crate::move_item::world::{Found, Place, TYPE, Target, World};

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

/// The whole path of `num::cast` where a star in a block brings `num`, `super::num::cast` for
/// `use super::*;`, and whether it starts with `::`.
pub(in crate::move_item) fn by_block(
    world: &World,
    place: &Place,
    (around, stars): (&Around, &[Star]),
    parts: &[String],
) -> Option<(Vec<String>, bool)> {
    let first = parts.first()?;
    if matches!(first.as_str(), "self" | "super" | "crate") {
        return None;
    }
    let all = by_star(world, place, (around, stars), (first, TYPE));
    let (star, _) = all.into_iter().next()?;
    Some((
        [star.parts.as_slice(), &parts[1..]].concat(),
        star.is_global,
    ))
}
