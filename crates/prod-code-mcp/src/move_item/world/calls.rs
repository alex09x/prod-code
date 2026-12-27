/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The imports that a module gets from the call of a macro: `std_prelude!();`.

use super::solver::Solver;
use super::target::{By, Found, Target};
use super::{MACRO, Place, TYPE};

impl Solver<'_, '_> {
    /// What the imports bring by `name` that the macros called in the module at `place` write there.
    pub(super) fn by_calls(&mut self, place: &Place, (name, kinds): (&str, u8)) -> Vec<Found> {
        let mut found = Vec::new();
        for call in &place.scope().calls {
            let macros = match call.parts.as_slice() {
                [one] if !call.is_global => self.ask(place, (one, MACRO), place),
                parts => self.walk(place, (parts, call.is_global), MACRO, place),
            };
            let world = self.world();
            let uses: Vec<_> = world.uses_by(&macros).collect();
            for (leaf, home) in uses {
                if leaf.local.as_deref().is_some_and(|it| it != name) {
                    continue;
                }
                let home = home.unwrap_or(place.clone());
                let path = (leaf.parts.as_slice(), leaf.is_global);
                let brought = match leaf.local {
                    Some(_) => self.walk(&home, path, kinds, place),
                    None => {
                        let modules = self.walk(&home, path, TYPE, place);
                        let modules = modules.into_iter().filter_map(|it| match it.target {
                            Target::Module(it) => Some(it),
                            _ => None,
                        });
                        let modules: Vec<Place> = modules.collect();
                        let own = modules.iter().map(|it| self.ask(it, (name, kinds), place));
                        own.collect::<Vec<_>>().concat()
                    }
                };
                found.extend(brought.into_iter().map(|mut it| {
                    it.by = By::Call;
                    it.conditions.extend(call.conditions.iter().cloned());
                    it
                }));
            }
        }
        found
    }
}
