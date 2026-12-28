/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The paths of an item that start with `self`, `super` or `crate`, and the names that macros write in
//! its module.

use super::names::{Names, Role, Used};
use super::{Moving, Needs};
use crate::move_item::world::{By, Found, InMacro, MACRO, Place, TYPE, Target};
use std::collections::BTreeSet;

/// The same name where nobody can write another one, as a macro says it.
fn unwritten(used: &Used) -> Used {
    let role = match used.role {
        Role::Plain | Role::Import => Role::Import,
        _ => Role::Text,
    };
    Used {
        role,
        ..used.clone()
    }
}

impl Moving<'_> {
    /// A path from `self`, `super` or `crate` on.
    pub(super) fn path(&self, used: &Used, needs: &mut Needs) {
        let keys = |found: Vec<Found>| -> BTreeSet<String> {
            found.iter().map(|it| it.target.key()).collect()
        };
        let there = |parts: &[String]| keys(self.world.follow(self.new, parts, false, u8::MAX));
        let supers = used.parts.iter().take_while(|it| *it == "super").count();
        let is_inner = used.parts[0] != "crate" && supers < used.depth;
        if is_inner || (used.parts[0] == "self" && used.depth > 0) {
            return;
        }
        // The path as it is in the module of the item, and not in one that the item has.
        let count = if used.parts[0] == "crate" {
            1
        } else {
            supers.max(1)
        };
        let supers = supers - used.depth.min(supers);
        let own = match (used.parts[0].as_str(), supers) {
            ("crate", _) => vec!["crate".to_string()],
            (_, 0) => vec!["self".to_string()],
            _ => vec!["super".to_string(); supers],
        };
        let whole = [&own, &used.parts[count..]].concat();
        let was = keys(self.world.follow(self.old, &whole, false, u8::MAX));
        if was.is_empty() || was == there(&whole) {
            return;
        }
        // `self::take` can have it from an import, and the new module gets that one too.
        if own[0] == "self" && used.parts.len() > count {
            let mut one = used.clone();
            one.parts.drain(..count);
            one.places.drain(..count);
            let name = one.parts[0].clone();
            let kinds = if one.parts.len() > 1 { TYPE } else { u8::MAX };
            let is_brought = |it: &Found| !matches!(it.by, By::Own);
            let before = self.world.lookup(self.old, &name, kinds);
            let mut more = Needs::default();
            if !before.is_empty() && before.iter().all(is_brought) {
                self.name(&name, (kinds, &[one]), &mut more);
            }
            if more.edits.is_empty() && more.problems.is_empty() && !more.imports.is_empty() {
                needs.imports.extend(more.imports);
                return;
            }
        }
        let (old, new) = (self.old.module(), self.new.module());
        if own[0] != "crate" && supers <= old.len() {
            // A child goes on by `super`, and others from the crate on.
            let start: Vec<String> = match new.starts_with(old) {
                true => vec!["super".to_string(); new.len() - old.len() + supers],
                false => {
                    let above = old[..old.len() - supers].iter().cloned();
                    ["crate".to_string()].into_iter().chain(above).collect()
                }
            };
            let leads = there(&[&start, &used.parts[count..]].concat()) == was;
            let closed = if leads {
                Vec::new()
            } else {
                self.closed_on(&whole)
            };
            if leads || !closed.is_empty() {
                needs.closed.extend(closed);
                let last = used.places[count - 1] + used.parts[count - 1].len();
                let more = match new.starts_with(old) {
                    true => "super::".repeat(used.depth),
                    false => String::new(),
                };
                let start = format!("{more}{}", start.join("::"));
                needs.edits.push((used.places[0]..last, start));
                return;
            }
        }
        let closed = self.closed_on(&whole);
        if own[0] == "crate" && !closed.is_empty() {
            return needs.closed.extend(closed);
        }
        needs.problems.push(self.is_closed(&used.parts.join("::")));
    }

    pub(super) fn is_closed(&self, name: &str) -> String {
        let (old, new) = self.called;
        let own = self.world.lookup(self.old, name, u8::MAX);
        match own.is_empty() || own.iter().any(|it| it.by == By::Own) {
            true => {
                format!(
                    "the item uses `{name}`, which is private to {old}, and {new} cannot have it"
                )
            }
            false => format!("the item uses `{name}`, and {new} cannot have it"),
        }
    }

    /// The names that the macros which the item calls have from its module: those that they write, and
    /// the ones of other macros.
    pub(super) fn of_macros(&self, names: &Names, all: &[InMacro], needs: &mut Needs) {
        for used in all.iter().flat_map(|it| &it.used) {
            let name = used.parts[0].as_str();
            let is_itself = name == self.item.name && used.kinds & self.item.kinds != 0;
            let is_path = matches!(name, "self" | "super" | "crate") || used.is_global;
            if is_path || is_itself {
                continue;
            }
            let there = |place: &Place| self.world.lookup(place, name, used.kinds);
            let (before, after) = (there(self.old), there(self.new));
            if after.is_empty() {
                self.name(name, (used.kinds, &[unwritten(used)]), needs);
                continue;
            }
            // Of another crate or of a word in tokens the compiler knows whether that is right.
            let is_known = |it: &Found| !matches!(it.target, Target::Other(_));
            let is_other = |it: &Found| !before.iter().any(|one| one.target.is(&it.target));
            let is_sure = used.role == Role::Plain && before.iter().chain(&after).all(is_known);
            if is_sure && !before.is_empty() && after.iter().any(is_other) {
                let (old, new) = self.called;
                needs.problems.push(format!(
                    "`{name}` is another one in {new} than in {old}, and a macro that the item calls \
                     uses it"
                ));
            }
        }
        let calls = names.used.iter().chain(&names.by_import);
        for call in calls.filter(|it| it.is_called(names)) {
            for own in self.world.inner_calls(self.old, call) {
                let name = own.parts[0].clone();
                self.name(&name, (MACRO, &[unwritten(&own)]), needs);
            }
        }
    }
}
