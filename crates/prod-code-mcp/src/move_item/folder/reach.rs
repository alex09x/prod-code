/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! How a module can go on having what another one has by a name, after the move.

use crate::move_item::needs::{Closed, Moving, Way, declared};
use crate::move_item::world::{By, Found, Named, Place, TYPE, World};
use std::collections::BTreeSet;

/// The path by which code in `place` can have what is `found` in the module `home` by that name, and
/// what has to be open for it. `None` when nothing leads there, or no path is necessary.
pub(super) fn way(
    after: &World,
    (home, place): (&Place, &Place),
    (name, found): (&str, &Found),
) -> Option<(String, Option<Closed>)> {
    let nothing = Named {
        name: String::new(),
        kinds: 0,
        attributes: Vec::new(),
        visibility: None,
        span: 0..0,
        is_constant: false,
        is_module: false,
        krate: None,
        variants: Vec::new(),
        members: Vec::new(),
    };
    let moving = Moving {
        world: after,
        old: home,
        new: place,
        item: &nothing,
        called: ("", ""),
        conditions: &[],
        different: &BTreeSet::new(),
        is_placed: true,
    };
    let (Way::Path(path), closed) = moving.way(name, found) else {
        return None;
    };
    // `low::take` by a star over the module that has `mod low;`
    let first = path.split("::").next().unwrap_or_default();
    let by = after.lookup(place, first, TYPE);
    let is_by_star = by.iter().any(|it| matches!(it.by, By::Star(_)));
    let plain = declared(&found.target).filter(|_| is_by_star);
    let path = plain.map_or(path, |it| match it.rsplit("::").next() == Some(name) {
        true => it,
        false => format!("{it} as {name}"),
    });
    Some((path, closed))
}

/// The modules of a file, that of the file first.
pub(super) fn modules(world: &World, file: &std::path::Path) -> Vec<Place> {
    let mut own = world.nodes_of(file).filter(|it| it.scope.start == 0);
    let top = own.next().and_then(|it| world.top(it));
    top.map_or(Vec::new(), |it| it.siblings())
}
