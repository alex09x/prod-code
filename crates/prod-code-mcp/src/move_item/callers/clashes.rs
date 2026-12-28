/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What an item meets where it arrives: another thing of its name that somebody has by a star.

use super::{Callers, Followed, Texts};
use crate::move_item::item::display;
use crate::move_item::needs::{Role, is_in_all_modules, names};
use crate::move_item::rust_syntax::unwrapped;
use crate::move_item::world::{By, Named, Place, TYPE, Target};
use ra_ap_syntax::AstNode;

impl Callers<'_> {
    /// Tells the modules for which the name of the item means another thing after the move, or two.
    /// `kinds` are those of its name, and it `has_moved` or is just open to more than before.
    pub fn clashes(&self, kinds: u8, texts: &Texts, done: &mut Followed, has_moved: bool) {
        let what = match has_moved {
            true => "the item".to_string(),
            false => {
                let owner = &self.to[0];
                let module = self
                    .graph_after()
                    .of_module(&owner.identity, &owner.module.segments)
                    .next();
                let file = module.map_or(&owner.file, |it| &it.file);
                format!(
                    "that of {}, which has to be `pub(crate)` now,",
                    display(self.root, file)
                )
            }
        };
        let (was, is) = (self.was(), self.is());
        let after = self.after(texts);
        let open = self.before.open_modules(&self.to[0].identity);
        for owner in self.before.nodes().filter(|it| it.scope.start == 0) {
            let Some(text) = self.before.text(&owner.file) else {
                continue;
            };
            let shows = text.contains("pub use") && text.contains('*');
            if !text.contains('*') || !(shows || text.contains(self.name)) {
                continue;
            }
            for place in self.modules(&self.before, owner) {
                let has_star = place.scope().uses.iter().any(|it| it.local.is_none());
                if !has_star {
                    continue;
                }
                let before = self.before.lookup(&place, self.name, kinds);
                // Two that are never in one build do not meet.
                let mut others = before.iter().filter(|it| it.conditions.is_empty());
                let other = others.find(|it| !was.contains(&it.target.key()));
                let is_constant = other.is_some_and(|it| it.target.is_constant());
                let now = after.places(&owner.identity, place.module());
                let now = now.iter().find(|it| it.file.owner.file == owner.file);
                let Some(now) = now else { continue };
                let there = after.lookup(now, self.name, kinds);
                let arrives = there
                    .iter()
                    .any(|it| is.contains(&it.target.key()) && it.conditions.is_empty());
                let Some(other) = other.map(|it| it.target.key()) else {
                    if before.is_empty() && arrives && self.has_plain_use(&place) {
                        self.hides(&place, &what, done);
                    }
                    // A trait can have a function of a name that is called there.
                    let is_trait = |it: &Named| !it.members.is_empty();
                    let mut traits = there.iter().filter_map(|it| it.target.item());
                    if arrives && traits.any(is_trait) {
                        done.users.insert(owner.file.clone());
                    }
                    continue;
                };
                let is_by_name = |by: By| matches!(by, By::Own | By::Import(_));
                let stays = there
                    .iter()
                    .any(|it| it.target.key() == other && is_by_name(it.by));
                if !arrives || stays {
                    continue;
                }
                let is_library = owner.kind == "lib" && owner.identity == self.to[0].identity;
                let is_shown = place.scope().uses.iter().any(|it| {
                    it.local.is_none() && it.is_public() && self.brings(&place, it, &other, kinds)
                });
                let called = display(self.root, &owner.file);
                if self.has_use(&place, is_constant) {
                    done.problems.push(format!(
                        "`{}` in {called} is another one, and {what} would take its place",
                        self.name
                    ));
                } else if has_moved && is_library && is_shown && open.contains(place.module()) {
                    done.problems.push(format!(
                        "{called} shows another `{}` to other crates, and they would have two",
                        self.name
                    ));
                }
            }
        }
    }

    /// The module at `place` uses the name, and nothing in the checkout tells what it is: something
    /// that all modules have, or by the star of another crate. The compiler tells the rest.
    fn hides(&self, place: &Place, what: &str, done: &mut Followed) {
        let mut stars = place.scope().uses.iter().filter(|it| it.local.is_none());
        let is_of_others = stars.any(|it| {
            let found = self.before.follow(place, &it.parts, it.is_global, TYPE);
            found.iter().any(|it| matches!(it.target, Target::Other(_)))
        });
        let file = &place.file.owner.file;
        if is_of_others || is_in_all_modules(self.name, self.shape.kinds) {
            done.problems.push(format!(
                "`{}` in {} is that of another crate, and {what} would take its place",
                self.name,
                display(self.root, file)
            ));
        }
        done.users.insert(file.clone());
    }

    /// Whether the code of the module says the name alone, where that has a meaning for sure.
    fn has_plain_use(&self, place: &Place) -> bool {
        let file = &place.file;
        let tree = unwrapped(&file.text, file.edition).tree;
        let used = names(tree.syntax(), &|_| false).used;
        used.iter().any(|it| {
            let is_it = it.parts[0] == self.name && it.role == Role::Plain;
            is_it && place.scope().span.contains(&it.places[0])
        })
    }

    /// Whether the star brings the thing with that key.
    fn brings(
        &self,
        place: &Place,
        star: &crate::move_item::world::Use,
        key: &str,
        kinds: u8,
    ) -> bool {
        let parts = [star.parts.as_slice(), &[self.name.to_string()]].concat();
        let found = self.before.follow(place, &parts, star.is_global, kinds);
        found.iter().any(|it| it.target.key() == key)
    }

    /// Whether the code of the module uses the name alone, or a module in it that has all of its names.
    fn has_use(&self, place: &Place, is_constant: bool) -> bool {
        let file = &place.file;
        let tree = unwrapped(&file.text, file.edition).tree;
        let used = names(tree.syntax(), &|it| is_constant && it == self.name).used;
        let mut places = used.iter().filter(|it| {
            // `b::take` goes by the module `b`, and so does `use b::take;`.
            let is_head = self.shape.is_module && it.parts.len() > 1 && !it.is_global;
            let is_alone = it.parts.len() == 1 && it.role != Role::Import;
            it.parts[0] == self.name && (is_alone || is_head)
        });
        places.any(|it| {
            let at = it.places[0];
            let around = file.scopes.iter().filter(|it| it.span.contains(&at));
            let inner = around.min_by_key(|it| it.span.len());
            inner.is_some_and(|it| it.span == place.scope().span)
        })
    }
}
