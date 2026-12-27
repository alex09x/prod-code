/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Names that no module of the checkout has.

use super::known::is_the_known;
use super::names::Used;
use super::{Moving, Needs, Wanted, common, ways};
use crate::move_item::world::{Found, MACRO, Place, TYPE, Target, conditions};

impl Moving<'_> {
    /// A name that no module of the checkout has: of the prelude, of a macro, or by a star of another
    /// crate.
    pub(crate) fn unknown(
        &self,
        name: &str,
        (kinds, is_sure): (u8, bool),
        (uses, after): (&[Used], &[Found]),
        needs: &mut Needs,
    ) {
        let uses_of_old = &self.old.scope().uses;
        let outer: Vec<usize> = (0..uses_of_old.len())
            .filter(|index| self.world.can_have_more(self.old, &uses_of_old[*index]))
            .collect();
        // `extern crate alloc;` in the root is the crate that `alloc::` leads to in all modules.
        let parts = [name.to_string()];
        let meant = self.world.follow(self.old, &parts, false, TYPE);
        let is_meant = |it: &Found| {
            let key = it.target.key();
            meant.iter().any(|it| it.target.key() == key)
        };
        let mut others = after.iter().filter(|it| !is_meant(it));
        let other = others.find(|it| !is_the_known(name, &it.target.key()));
        if let Some(other) = other.filter(|_| is_sure) {
            let is_plain = self.is_prelude(name) && !matches!(name, "alloc" | "core" | "std");
            let own = match is_plain {
                true => self.std_path(name),
                // `util::size` of the crate `util` beside a module `util`
                false => self.crate_path(name, &meant).filter(|_| {
                    let is_path = |it: &Used| it.parts.len() > 1;
                    uses.iter().all(is_path)
                }),
            };
            if own.is_some_and(|path| self.written_out(name, uses, &path, needs)) {
                return;
            }
            let is_doubt = !outer.is_empty() && !self.different.contains(name);
            return self.another(name, uses, other.by, is_doubt, needs);
        }
        // `avx2_cpuid::init()` in what `cfg_if!` gets
        let is_path = || uses.iter().any(|it| it.parts.len() > 1);
        let is_made = || self.world.made_in(self.old, name).is_some();
        if kinds == MACRO || self.is_prelude(name) || !(is_sure || (is_path() && is_made())) {
            return;
        }
        let around = common(uses.iter().map(|it| &it.around));
        if let Some((path, own, from)) = self.made(name) {
            let import = from.and_then(|it| self.old.scope().uses.get(it));
            needs.by_method.extend(import.map(|it| it.parts.join("::")));
            // The new module has it by a star of its own.
            if path.is_empty() {
                return;
            }
            let from = from.filter(|_| import.is_some_and(|it| it.local.is_some()));
            return needs.imports.push(Wanted {
                name: Some(name.to_string()),
                path,
                conditions: self.wanted(conditions(&own).chain(&around)),
                from,
            });
        }
        for index in outer {
            let star = &uses_of_old[index];
            let start = if star.is_global { "::" } else { "" };
            let path = match star.is_global {
                true => star.parts.join("::"),
                false => ways::absolute(self, &star.parts).unwrap_or(star.parts.join("::")),
            };
            let conditions = self.wanted(conditions(&star.attributes).chain(&around));
            if self.has_star((&star.parts, &path), star.is_global, &conditions) {
                needs.by_method.push(star.parts.join("::"));
                continue;
            }
            needs.imports.push(Wanted {
                name: None,
                path: format!("{start}{path}::*"),
                conditions,
                from: Some(index),
            });
        }
    }

    /// Whether the new module has that star of the old one, for all builds with the `conditions`.
    pub(super) fn has_star(
        &self,
        (parts, path): (&[String], &str),
        is_global: bool,
        wanted: &[String],
    ) -> bool {
        let mut stars = self.new.scope().uses.iter().filter(|it| it.local.is_none());
        stars.any(|it| {
            let is_it =
                it.is_global == is_global && (it.parts == parts || it.parts.join("::") == path);
            is_it && conditions(&it.attributes).all(|it| wanted.contains(it))
        })
    }

    /// The path of what the call of a macro makes, with the attributes and the index of the import that
    /// brings it. The compiler tells when it is another one.
    pub(crate) fn made(&self, name: &str) -> Option<(String, Vec<String>, Option<usize>)> {
        let mut uses = self.old.scope().uses.iter().enumerate();
        let import = uses.find(|(_, it)| it.local.as_deref() == Some(name));
        if let Some((index, it)) = import {
            let path = ways::absolute(self, &it.parts);
            let path = path.unwrap_or_else(|| it.parts.join("::"));
            let path = match it.parts.last().is_some_and(|it| it == name) {
                true => path,
                false => format!("{path} as {name}"),
            };
            return Some((path, it.attributes.clone(), Some(index)));
        }
        let (made, when) = self.world.made_in(self.old, name)?;
        // A star of the old module can bring it, and one of the new module.
        let by_star = |place: &Place| {
            place.scope().uses.iter().position(|it| {
                let found = self.world.follow(place, &it.parts, it.is_global, TYPE);
                let mut modules = found.iter().filter_map(|it| match &it.target {
                    Target::Module(it) => self.world.made_in(it, name).map(|(it, _)| it),
                    _ => None,
                });
                it.local.is_none() && modules.any(|it| it.is(&made))
            })
        };
        let from = by_star(self.old);
        let path = match by_star(self.new) {
            Some(_) => String::new(),
            None => format!("{}::{name}", ways::called(self.old, &made)),
        };
        Some((path, when, from))
    }
}
