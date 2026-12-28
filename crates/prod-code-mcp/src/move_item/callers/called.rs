/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What the crates call the item, in its old place and in its new one.

use super::Callers;
use crate::move_item::ownership::Owner;
use crate::move_item::world::{Found, TYPE, Target, World};
use ra_ap_syntax::Edition;
use std::collections::BTreeSet;

/// `::shop::a::take`, which a macro of another crate writes for those who have the library `shop`.
fn from_outside(owner: &Owner, name: &str) -> String {
    let module = owner.module.segments.iter().map(String::as_str);
    let path: Vec<&str> = [owner.module.krate.as_str()]
        .into_iter()
        .chain(module)
        .chain([name])
        .collect();
    format!("::{}", path.join("::"))
}

/// What a world calls the item in one of its modules, once for each crate that has the file.
pub(in crate::move_item) fn keys(
    owners: &[Owner],
    name: &str,
    is_module: bool,
) -> BTreeSet<String> {
    let key = |owner: &Owner| {
        let parts = owner.module.segments.iter().map(String::as_str);
        let path: Vec<&str> = ["crate"].into_iter().chain(parts).chain([name]).collect();
        let end = if is_module { "::" } else { "" };
        format!("{} {}{end}", owner.identity, path.join("::"))
    };
    owners.iter().map(key).collect()
}

impl Callers<'_> {
    /// What a world calls the item in its old place, and in its new one.
    pub(super) fn was(&self) -> BTreeSet<String> {
        self.keys(self.from)
    }

    pub(super) fn is(&self) -> BTreeSet<String> {
        self.keys(self.to)
    }

    pub(super) fn keys(&self, owners: &[Owner]) -> BTreeSet<String> {
        let homes = self.homes(owners);
        let mut keys = keys(&homes, self.name, self.shape.is_module);
        if self.shape.is_exported {
            keys = keys.into_iter().map(|it| format!("{it}!")).collect();
        }
        // Nobody has it so who can have it by its name in the crate.
        let libraries = homes.iter().filter(|it| it.kind == "lib");
        keys.extend(libraries.map(|it| from_outside(it, self.name)));
        keys
    }

    /// The path that code without a dependency on the library writes for the item in its new place, when
    /// other crates can have it there.
    pub(super) fn path_from_outside(&self, after: &World) -> Option<String> {
        let homes = self.homes(self.to);
        let library = homes.iter().find(|it| it.kind == "lib")?;
        self.is_open_to_all(after)
            .then(|| from_outside(library, self.name))
    }

    /// The modules that have the item for others. `#[macro_export]` puts a macro into the root of its
    /// crate.
    pub(super) fn homes(&self, owners: &[Owner]) -> Vec<Owner> {
        let homes = owners.iter().cloned().map(|mut it| {
            if self.shape.is_exported {
                it.module.segments.clear();
            }
            it
        });
        homes.collect()
    }

    /// What a file calls the item in its new place, if its crate knows the other one.
    pub(super) fn path_for(&self, owners: &[Owner]) -> Option<String> {
        let module = self
            .graph_after()
            .caller_spelling(owners, &self.homes(self.to));
        let path = format!("{}::{}", module.ok()?, self.name);
        // `::kit::take` is `kit::take` where nothing else is called `kit`.
        let is_other = |it: &Found| match &it.target {
            Target::Module(it) => it.krate() != self.to[0].identity || !it.module().is_empty(),
            _ => true,
        };
        let is_plain = |krate: &str| {
            let places = self.modules_before(&owners[0]);
            let mut names = places
                .iter()
                .flat_map(|it| self.before.lookup(it, krate, TYPE));
            owners[0].edition != Edition::Edition2015 && !names.any(|it| is_other(&it))
        };
        let plain = path.strip_prefix("::");
        let plain = plain.filter(|it| is_plain(it.split("::").next().unwrap_or(it)));
        Some(plain.map_or(path.clone(), String::from))
    }
}
