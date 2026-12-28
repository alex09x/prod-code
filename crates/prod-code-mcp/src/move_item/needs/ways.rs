/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The path by which a module can import what another one has.

use super::{Closed, Moving};
use crate::move_item::macros::can_stand_behind;
use crate::move_item::rust_syntax::exclude;
use crate::move_item::world::{By, Found, MACRO, Place, TYPE, Target};

pub(in crate::move_item) enum Way {
    /// The path of an import.
    Path(String),
    /// It has the name without one, as that of a macro above it.
    Free,
    /// Nothing leads there.
    Closed,
}

/// How the new module of `moving` can have `name`, which is `found` in the old one.
pub(super) fn way(moving: &Moving, name: &str, found: &Found) -> Way {
    let key = found.target.key();
    let leads = |path: &str| {
        let is_global = path.starts_with("::");
        let parts = path.trim_start_matches("::").split("::");
        let parts: Vec<String> = parts.map(String::from).collect();
        let there = moving.world.follow(moving.new, &parts, is_global, u8::MAX);
        // Its twin for the other builds can be open.
        let is_it =
            |it: &Found| it.target.key() == key && !exclude(&it.conditions, &found.conditions);
        there.iter().any(is_it)
    };
    let mut ways = Vec::new();
    let (old, new) = (moving.old, moving.new);
    if let By::Import(index) | By::Star(index) = found.by {
        let import = &old.scope().uses[index];
        let mut parts = import.parts.clone();
        if import.local.is_none() {
            parts.push(name.to_string());
        }
        let start = if import.is_global { "::" } else { "" };
        ways.push(format!("{start}{}", parts.join("::")));
        // `use settings::Settings;` goes by a name of the old module.
        ways.extend(absolute(moving, &parts));
    }
    if new.module().starts_with(old.module()) {
        let up = new.module().len() - old.module().len();
        ways.push(format!("{}{name}", "super::".repeat(up)));
    }
    ways.extend(declared(&found.target));
    ways.push(format!("{}::{name}", old.path()));
    let Some(path) = ways.into_iter().find(|it| leads(it)) else {
        return of_macro(moving, found);
    };
    let last = path.rsplit("::").next().unwrap_or(&path);
    match last == name {
        true => Way::Path(path),
        false => Way::Path(format!("{path} as {name}")),
    }
}

impl Moving<'_> {
    /// The same, also for what is closed to the new module: with `pub(crate)` all of the crate can have
    /// it. That is told as well.
    pub(in crate::move_item) fn way(&self, name: &str, found: &Found) -> (Way, Option<Closed>) {
        match way(self, name, found) {
            Way::Closed => match self.closed(found) {
                Some((path, closed)) => {
                    let is_it = path.rsplit("::").next() == Some(name);
                    let path = if is_it {
                        path
                    } else {
                        format!("{path} as {name}")
                    };
                    (Way::Path(path), Some(closed))
                }
                None => (Way::Closed, None),
            },
            way => (way, None),
        }
    }

    /// What stands on a path of the old module that the new one cannot name, as far as the crate can
    /// open it: `mod imp`, and `pub(super) fn open` there.
    pub(super) fn closed_on(&self, parts: &[String]) -> Vec<Closed> {
        let mut closed: Vec<Closed> = Vec::new();
        let is_open = |visibility: &Option<String>, place: &Place| {
            self.world.is_open(visibility.as_deref(), place, self.new)
        };
        // The path goes on by an import of the module above.
        let is_by_import = |parts: &[String]| {
            let (name, above) = (&parts[parts.len() - 1], &parts[..parts.len() - 1]);
            let above = self.world.follow_in_code(self.old, above, false, TYPE);
            above.iter().any(|it| match &it.target {
                Target::Module(place) => {
                    let mut uses = place.scope().uses.iter();
                    uses.any(|it| it.local.as_ref() == Some(name))
                }
                _ => false,
            })
        };
        for end in 1..=parts.len() {
            let kinds = if end < parts.len() { TYPE } else { u8::MAX };
            let found = self
                .world
                .follow_in_code(self.old, &parts[..end], false, kinds);
            for one in found {
                let Some((_, own)) = self.closed(&one) else {
                    continue;
                };
                let homes = self.world.places(self.old.krate(), &own.module);
                let is_hidden = homes.iter().any(|place| {
                    let mut items = place.scope().items.iter();
                    items.any(|it| {
                        let is_it = it.name == own.name && it.kinds & own.kinds != 0;
                        is_it && !is_open(&it.visibility, place)
                    })
                });
                let is_shown = end > 1 && is_by_import(&parts[..end]);
                let own = Closed { is_shown, ..own };
                closed.extend(is_hidden.then_some(own));
            }
            // `pub(super) use unix::open;` in the module above
            let above = self
                .world
                .follow_in_code(self.old, &parts[..end - 1], false, TYPE);
            for one in above {
                let Target::Module(place) = &one.target else {
                    continue;
                };
                let name = &parts[end - 1];
                let mut uses = place.scope().uses.iter();
                let is_hidden = uses.any(|it| {
                    let is_it = it.local.as_ref() == Some(name) && it.visibility.is_some();
                    is_it && !is_open(&it.visibility, place)
                });
                if is_hidden && place.krate() == self.new.krate() {
                    closed.push(Closed {
                        module: place.module().to_vec(),
                        name: name.clone(),
                        kinds,
                        is_shown: false,
                    });
                }
            }
        }
        closed
    }

    /// The path of something that the crate declares, and what that is.
    fn closed(&self, found: &Found) -> Option<(String, Closed)> {
        let (place, closed) = match &found.target {
            Target::Item(place, index) | Target::Variant(place, index, _) => {
                let item = &place.scope().items[*index];
                // `pub(crate) use five;` gives a macro a path, and not in the edition 2015.
                let is_old = place.file.edition == ra_ap_syntax::Edition::Edition2015;
                let is_plain = !item.is_exported() && !(is_old && item.is_by_order());
                let closed = Closed {
                    module: place.module().to_vec(),
                    name: item.name.clone(),
                    kinds: item.kinds,
                    is_shown: false,
                };
                (place, is_plain.then_some(closed)?)
            }
            Target::Module(place) => {
                let (name, above) = place.module().split_last()?;
                let closed = Closed {
                    module: above.to_vec(),
                    name: name.clone(),
                    kinds: TYPE,
                    is_shown: false,
                };
                (place, closed)
            }
            Target::Other(_) => return None,
        };
        let is_near = [self.old, self.new]
            .iter()
            .all(|it| it.krate() == place.krate());
        Some((declared(&found.target).filter(|_| is_near)?, closed))
    }
}

/// A macro of `macro_rules!` is there in all that comes behind it, also without a path.
fn of_macro(moving: &Moving, found: &Found) -> Way {
    let Target::Item(place, index) = &found.target else {
        return Way::Closed;
    };
    let item = &place.scope().items[*index];
    let (world, new) = (moving.world, moving.new);
    if moving.is_placed {
        let there = world.lookup(new, &item.name, MACRO);
        let is_it = there.iter().any(|it| it.target.is(&found.target));
        return if item.is_by_order() && is_it {
            Way::Free
        } else {
            Way::Closed
        };
    }
    // `#[macro_use] mod macros;` above the new module has it as well.
    let is_brought = |end: usize| {
        let above = world.places(new.krate(), &new.module()[..end]);
        above.iter().any(|it| {
            let mut items = it.scope().items.iter();
            items.any(|one| world.brings_macro(it, one, &item.name))
        })
    };
    let is_above = new.krate() == place.krate()
        && (new.module().starts_with(place.module()) || (0..=new.module().len()).any(is_brought));
    let there = world.lookup(new, &item.name, MACRO);
    let is_there = there.iter().any(|it| it.target.is(&found.target));
    let can_be = is_there || can_stand_behind(world, new, &item.name);
    match item.is_by_order() && is_above && can_be {
        true => Way::Free,
        false => Way::Closed,
    }
}

/// The path from the crate on that `parts` of an import in the old module lead to.
pub(super) fn absolute(moving: &Moving, parts: &[String]) -> Option<String> {
    let (last, above) = parts.split_last()?;
    if above.is_empty() {
        return None;
    }
    let found = moving.world.follow(moving.old, above, false, TYPE);
    let module = found.into_iter().find_map(|it| match it.target {
        Target::Module(place) => Some(called(moving.old, &place)),
        target => declared(&target),
    })?;
    Some(format!("{module}::{last}"))
}

/// The module at `place` for code in the crate of `from`.
pub(super) fn called(from: &Place, place: &Place) -> String {
    match from.krate() == place.krate() {
        true => place.path(),
        false => {
            let name = &place.file.owner.module.krate;
            place.path().replacen("crate", name, 1)
        }
    }
}

/// The path by which the thing is declared.
pub(in crate::move_item) fn declared(target: &Target) -> Option<String> {
    match target {
        Target::Item(place, _) => {
            let item = target.item()?;
            let module = match item.is_exported() {
                true => "crate".to_string(),
                false => place.path(),
            };
            Some(format!("{module}::{}", item.name))
        }
        Target::Variant(place, _, variant) => {
            let name = &target.item()?.name;
            Some(format!("{}::{name}::{variant}", place.path()))
        }
        Target::Module(place) => Some(place.path()),
        Target::Other(path) => Some(path.trim_start_matches("::").to_string()),
    }
}
