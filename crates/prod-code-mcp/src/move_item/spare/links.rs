/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The links in the documentation that go by an import. The compiler does not count them.

use super::Import;
use super::lost::{gone, leads};
use crate::move_item::needs::{linked, relinked};
use crate::move_item::rust_syntax::Condition;
use crate::move_item::world::{Place, World, module_at};
use ra_ap_syntax::Edition;
use std::collections::BTreeMap;

impl Import<'_> {
    /// The text of its file without the import, which is the one of the second world, with whole paths
    /// in the links that went by it. `None` when the documentation of another module goes by it too.
    pub fn relinked(&self, with: &World, without: &World) -> Option<String> {
        let place = self.place(with)?;
        let (owner, edition) = (&place.file.owner, place.file.edition);
        let modules = |world: &World| world.top(owner).map_or(Vec::new(), |it| it.siblings());
        // The second world has the same modules, and an import less.
        let (modules, after) = (modules(with), modules(without));
        let text = &place.file.text;
        let mut names = BTreeMap::new();
        for span in linked(text, edition) {
            let name = &text[span.clone()];
            let Some(module) = module_at(&modules, span.start) else {
                continue;
            };
            let own = |world: &World, place: &Place| leads(world.lookup(place, name, u8::MAX));
            let left = after.get(module.index()).map(|it| own(without, it));
            let known = own(with, module);
            if gone(&Condition::True, &known, &left.unwrap_or_default()).is_none() {
                continue;
            }
            // A path in a link starts in its module, and that of the first edition does not.
            if module.index() != place.index() || edition == Edition::Edition2015 {
                return None;
            }
            let mut parts = self.one.parts.clone();
            if self.one.local.is_none() {
                parts.push(name.to_string());
            }
            names.insert(name.to_string(), parts.join("::"));
        }
        let text = after.first()?.file.text.to_string();
        let is_own =
            |at: usize| module_at(&after, at).is_some_and(|it| it.index() == place.index());
        Some(match names.is_empty() {
            true => text,
            false => relinked(&text, &names, is_own, edition),
        })
    }
}
