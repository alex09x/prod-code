/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Paths that go by an import which another module has for itself: `super::HashMap`, where the old
//! parent has `use std::collections::HashMap;`. The code gets the path of that import.

use super::reach::{modules, way};
use crate::move_item::execute::{Job, Written};
use crate::move_item::needs::{Closed, Role, names};
use crate::move_item::opened::for_users;
use crate::move_item::ownership::Owner;
use crate::move_item::rust_syntax::unwrapped;
use crate::move_item::world::{By, Found, Place, TYPE, Target, World, module_at};
use crate::move_module::rewrite_reference;
use ra_ap_syntax::AstNode;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// A path in the text, and the one that it gets.
struct Change {
    start: usize,
    /// The place of the name that is not open.
    at: usize,
    end: usize,
    is_import: bool,
    path: String,
}

/// Writes such paths in the files of the module and in those of its `users`.
pub(super) fn respelled(job: &Job, users: &BTreeSet<PathBuf>, written: &mut Written) {
    let moved = job.plan.later.iter().flat_map(|it| &it.moved);
    let moved: BTreeMap<&PathBuf, &PathBuf> = moved.collect();
    let old: BTreeSet<&&PathBuf> = moved.values().collect();
    let others = users.iter().filter(|it| !old.contains(it));
    let files: Vec<&PathBuf> = moved.keys().copied().chain(others).collect();
    for file in files {
        let after = job.plan.after(&written.texts);
        let (changes, closed) = private(&after, file);
        if changes.is_empty() && closed.is_empty() {
            continue;
        }
        let mut out = after.text(file).unwrap_or_default().to_string();
        let known = out.clone();
        for it in changes.iter().rev() {
            let plain = it.path.split(" as ").next().unwrap_or(&it.path);
            if !it.is_import {
                out.replace_range(it.start..it.end, plain);
                continue;
            }
            // `use super::Map as Other;` has a name of its own already.
            let rest = out[it.end..].trim_start();
            let is_named = rest.starts_with("as ") || rest.starts_with("::");
            let path = if is_named { plain } else { &it.path };
            out = rewrite_reference(&out, it.at, path, job.edition).unwrap_or(out);
        }
        if out != known {
            written.texts.insert(file.clone(), out);
        }
        for_users(job, &closed, written);
    }
}

/// The paths in a file that go by such an import, by their places, and what has to be open for the new
/// ones.
fn private(after: &World, file: &std::path::Path) -> (Vec<Change>, Vec<(Closed, Owner)>) {
    let new = modules(after, file);
    let (Some(first), Some(text)) = (new.first(), after.text(file)) else {
        return Default::default();
    };
    let tree = unwrapped(&text, first.file.edition).tree;
    let code = names(tree.syntax(), &|_| false);
    let mut changes: BTreeMap<usize, Change> = BTreeMap::new();
    let mut closed = Vec::new();
    let own = code
        .used
        .iter()
        .filter(|it| it.imported == 0 && it.parts.len() > 1);
    for used in own {
        let Some(place) = module_at(&new, used.places[0]) else {
            continue;
        };
        // The compiler tells of a module in the body of a function.
        if used.depth > place.module().len() - first.module().len() {
            continue;
        }
        let is_import = used.role == Role::Import;
        let leads = |parts: &[String], kinds: u8| match is_import {
            true => after.follow(place, parts, used.is_global, kinds),
            false => after.follow_in_code(place, parts, used.is_global, kinds),
        };
        for end in 2..=used.parts.len() {
            let above = leads(&used.parts[..end - 1], TYPE);
            let module = above.iter().find_map(|it| match &it.target {
                Target::Module(it) if it.krate() == place.krate() => Some(it),
                _ => None,
            });
            let Some(module) = module else { break };
            let kinds = if end < used.parts.len() {
                TYPE
            } else {
                u8::MAX
            };
            if !leads(&used.parts[..end], kinds).is_empty() {
                continue;
            }
            let name = &used.parts[end - 1];
            let Some(found) = by_import(after, module, (name, kinds)) else {
                break;
            };
            if let Some((path, own)) = way(after, (module, place), (name, &found)) {
                let user = Owner {
                    module: crate::move_item::ModulePath {
                        krate: place.file.owner.module.krate.clone(),
                        segments: place.module().to_vec(),
                    },
                    ..place.file.owner.clone()
                };
                closed.extend(own.map(|it| (it, user)));
                let at = used.places[end - 1];
                let change = Change {
                    start: used.places[0],
                    at,
                    end: at + name.len(),
                    is_import,
                    path,
                };
                changes.insert(at, change);
            }
            break;
        }
    }
    (changes.into_values().collect(), closed)
}

/// What the module has by that name from an import without a visibility.
fn by_import(world: &World, module: &Place, (name, kinds): (&str, u8)) -> Option<Found> {
    let mut found = world.lookup(module, name, kinds).into_iter();
    found.find(|it| match it.by {
        By::Import(index) | By::Star(index) => module.scope().uses[index].visibility.is_none(),
        _ => false,
    })
}
