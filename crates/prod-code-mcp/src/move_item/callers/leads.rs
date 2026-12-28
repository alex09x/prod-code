/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Whether a path in some file leads to the item in its new place.

use super::imports::Lack;
use super::occurrences::Occurrence;
use super::{Callers, User, parts_of};
use crate::move_item::item::display;
use crate::move_item::needs::{Role, negated};
use crate::move_item::rust_syntax::{Condition, condition_of, is_never};
use crate::move_item::world::{By, Found, Place, World};

impl Callers<'_> {
    /// Those of `found` that are the item in its new place. A name that two stars bring is none that
    /// code can use.
    pub(super) fn mine<'f>(&self, found: &'f [Found]) -> Vec<&'f Found> {
        let is = self.is();
        let is_star = |it: &Found| matches!(it.by, By::Star(_));
        let is_mine = |it: &Found| is.contains(&it.target.key());
        let is_other = |it: &&Found| is_star(it) && !is_mine(it) && it.target.item().is_some();
        let others: Vec<&Found> = found.iter().filter(is_other).collect();
        let meets = |it: &Found| {
            let is_apart = |other: &Found| {
                let mut own = it.conditions.iter();
                own.any(|own| {
                    let not = |one: &String| {
                        negated(one).as_ref() == Some(own) || negated(own).as_ref() == Some(one)
                    };
                    other.conditions.iter().any(not)
                })
            };
            is_star(it) && others.iter().any(|other| !is_apart(other))
        };
        let mine = found.iter().filter(|it| is_mine(it) && !meets(it));
        mine.collect()
    }

    /// Whether the path leads to the item in its new place.
    pub(super) fn leads(
        &self,
        after: &World,
        place: &Place,
        (parts, is_global): (&[String], bool),
    ) -> bool {
        let found = after.follow(place, parts, is_global, u8::MAX);
        !self.mine(&found).is_empty()
    }

    /// The same for a path that the code has already.
    pub(super) fn goes_on(&self, after: &World, place: &Place, one: &Occurrence) -> bool {
        let found = match one.role {
            _ if one.whole.is_some() => {
                let whole = one.whole.iter();
                let leads =
                    whole.map(|(it, is_global)| after.follow(place, it, *is_global, u8::MAX));
                leads.flatten().collect()
            }
            Role::Import if one.is_shown => after.follow_for_all(place, &one.parts, one.is_global),
            _ if one.is_by_import => after.follow(place, &one.parts, one.is_global, u8::MAX),
            Role::Import => after.follow(place, &one.parts, one.is_global, u8::MAX),
            _ => after.follow_in_code(place, &one.parts, one.is_global, u8::MAX),
        };
        let found = self.mine(&found);
        let mut ways = self.ways(one);
        ways.all(|way| self.is_there(after, place, &found, way))
    }

    /// The ways by which a use has the item that moves. Another one of its name for the other builds
    /// stays where it is.
    pub(super) fn ways<'o>(&'o self, one: &'o Occurrence) -> impl Iterator<Item = &'o Vec<String>> {
        let ways = one.ways.iter();
        ways.filter(|it| !is_never(&[it.as_slice(), self.conditions].concat()))
    }

    /// Whether a macro is there by its place alone. An import in one file is none for the others that
    /// call a macro with it.
    pub(super) fn goes_on_by_place(&self, after: &World, place: &Place, one: &Occurrence) -> bool {
        let is = self.is();
        let found = after.follow_in_code(place, &one.parts, false, one.kinds);
        let mut found = found.iter().filter(|it| it.by == By::Crate);
        found.any(|it| is.contains(&it.target.key()))
    }

    /// Whether `place` has the item by one of those `found` in all builds in which it had it, which are
    /// those with the conditions `known`. By `#[cfg(unix)] use child::*;` it is there in some of them
    /// only.
    pub(super) fn is_there(
        &self,
        after: &World,
        place: &Place,
        found: &[&Found],
        known: &[String],
    ) -> bool {
        let here = after.conditions_of(place);
        let known = [known, self.conditions, &here].concat();
        let is_whole = |it: &&Found| it.conditions.iter().all(|it| known.contains(it));
        // One import for `unix` and one for `not(unix)` are there for all.
        let each = found.iter().map(|it| condition_of(&it.conditions));
        let all = each.fold(Condition::False, |all, it| all.or(&it));
        found.iter().any(is_whole) || (!found.is_empty() && condition_of(&known).implies(&all))
    }

    /// Why a file that uses the item cannot have it from its new place.
    pub(super) fn is_closed(&self, user: &User, after: &World) -> String {
        let to = display(self.root, &self.to[0].file);
        let from = after.top(&user.owners[0]);
        let module = from.and_then(|it| after.closed_to(&self.to[0], &it));
        let why = module.map(|(module, file)| {
            let file = display(self.root, &file);
            format!(": `mod {module}` in {file} is closed to it")
        });
        format!(
            "{} uses `{}`, and cannot have it from {to}{}",
            display(self.root, &user.file),
            self.name,
            why.unwrap_or_default()
        )
    }

    /// Whether the code that lacks the item can name it by `path`, in all of its builds.
    pub(super) fn is_open(&self, after: &World, lack: &Lack, path: &str) -> bool {
        let (parts, is_global) = parts_of(path);
        let found = after.follow(&lack.place, &parts, is_global, u8::MAX);
        self.is_there(after, &lack.place, &self.mine(&found), &lack.conditions)
    }
}
