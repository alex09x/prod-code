/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What other crates can have of a library.

use super::{Callers, Texts};
use crate::move_item::ownership::Owner;
use crate::move_item::world::{By, Found, Place, World};

impl Callers<'_> {
    /// Whether other crates could name the item, and no path leads them to it any more.
    pub(super) fn is_gone_for_others(&self, texts: &Texts) -> bool {
        let shows = |world: &World, owners: &[Owner]| {
            let keys = self.keys(owners);
            let krate = &owners[0].identity;
            let open = world.open_modules(krate);
            let mut places = open.iter().flat_map(|it| world.places(krate, it));
            places.any(|place| {
                let found = world.shown(&place, self.name);
                found.iter().any(|it| keys.contains(&it.target.key()))
            })
        };
        self.from[0].kind == "lib"
            && self.shown.is_some_and(|it| it.is_public())
            && shows(&self.before, self.from)
            && !shows(&self.after(texts), self.to)
    }

    /// Whether other crates could have the item from the old module, and cannot have it from the new
    /// one.
    pub(super) fn leaves_the_library(&self, texts: &Texts) -> bool {
        let is_public = self.shown.is_some_and(|it| it.is_public());
        let (from, to) = (&self.from[0], &self.to[0]);
        is_public
            && from.kind == "lib"
            && self
                .before
                .open_modules(&from.identity)
                .contains(&from.module.segments)
            && !self
                .after(texts)
                .open_modules(&to.identity)
                .contains(&to.module.segments)
    }

    /// Whether a module showed the item to other crates by a star and no longer does.
    pub(super) fn lacks_a_star(&self, texts: &Texts) -> bool {
        if !self.shown.is_some_and(|it| it.is_public()) {
            return false;
        }
        let (was, is) = (self.was(), self.is());
        let after = self.after(texts);
        let mut nodes = self.before.nodes().filter(|it| it.scope.start == 0);
        nodes.any(|owner| {
            let text = self.before.text(&owner.file);
            if !text.is_some_and(|it| it.contains("pub use") && it.contains('*')) {
                return false;
            }
            self.modules(&self.before, owner).iter().any(|place| {
                let is_by_star = |it: &Found| match it.by {
                    By::Star(index) => place.scope().uses[index].is_public(),
                    _ => false,
                };
                let shown = self.before.shown(place, self.name);
                let mut shown = shown.iter().filter(|it| is_by_star(it));
                let has_it = |it: &Place| {
                    let found = after.shown(it, self.name);
                    found.iter().any(|it| is.contains(&it.target.key()))
                };
                let now = after.places(&owner.identity, place.module());
                shown.any(|it| was.contains(&it.target.key())) && !now.iter().any(has_it)
            })
        })
    }
}
