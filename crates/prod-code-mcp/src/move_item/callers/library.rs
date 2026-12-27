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
use crate::move_item::world::{Place, World};
use std::collections::BTreeSet;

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
                let mut uses = place.scope().uses.iter();
                let has_star = uses.any(|it| it.local.is_none() && it.is_public());
                let shown = |world: &World, place: &Place, keys: &BTreeSet<String>| {
                    let found = world.shown(place, self.name);
                    found.iter().any(|it| keys.contains(&it.target.key()))
                };
                let now = after.places(&owner.identity, place.module());
                has_star
                    && shown(&self.before, place, &was)
                    && !now.iter().any(|it| shown(&after, it, &is))
            })
        })
    }
}
