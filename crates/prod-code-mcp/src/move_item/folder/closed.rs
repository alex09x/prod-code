/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The code that names something in the module, or out of it, and what is closed to it after the move.

use super::paths::Paths;
use super::restored::traits_by;
use crate::move_item::callers::stars::by_block;
use crate::move_item::execute::Job;
use crate::move_item::needs::{Closed, Role, Used, names};
use crate::move_item::ownership::Owner;
use crate::move_item::rust_syntax::unwrapped;
use crate::move_item::world::{Found, MACRO, Place, TYPE, Target, World, module_at};
use ra_ap_syntax::AstNode;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

type Texts = BTreeMap<PathBuf, String>;

#[derive(Default)]
pub(super) struct Near {
    /// What is closed, each with a module that needs it. Both are as the move leaves them.
    pub closed: Vec<(Closed, Owner)>,
    /// The files that have something of the module, by whatever name.
    pub users: BTreeSet<PathBuf>,
}

/// Those names by which others have the module, or a part of it: `use crate::a as renamed;`.
fn aliases(paths: &Paths, before: &World, krate: &str) -> BTreeSet<String> {
    let mut all = BTreeSet::new();
    let tops = before.nodes().filter(|it| it.scope.start == 0);
    for owner in tops.filter(|it| it.identity == krate) {
        let modules = before.top(owner).map_or(Vec::new(), |it| it.siblings());
        for place in &modules {
            let uses = place.scope().uses.iter();
            let uses = uses.filter(|it| it.local.is_some() && it.local.as_ref() != it.parts.last());
            let own = uses.filter(|it| {
                let leads = before.follow(place, &it.parts, it.is_global, TYPE);
                leads.iter().any(|it| paths.leads_in(it))
            });
            all.extend(own.filter_map(|it| it.local.clone()));
        }
    }
    all
}

/// Looks at all paths in the crate that can have to do with the module.
pub(super) fn near(job: &Job, texts: &Texts) -> Near {
    let paths = Paths::of(job);
    let (before, after) = (job.plan.before(), job.plan.after(texts));
    let old = &job.plan.from[0];
    let crates: BTreeSet<&str> = job
        .plan
        .from
        .iter()
        .map(|it| it.identity.as_str())
        .collect();
    // `pub(super) fn open()` is for the module above alone.
    let moved = job.plan.later.iter().flat_map(|it| it.moved.values());
    let mut moved = moved.filter_map(|it| before.text(it));
    let has_narrow = moved.any(|it| it.contains("pub(super)") || it.contains("pub(in "));
    let names_of = crates.iter().flat_map(|it| aliases(&paths, &before, it));
    let mut names_of: BTreeSet<String> = names_of.collect();
    names_of.insert(job.name.clone());
    // Whoever calls `take!()` can have it without a word of the module.
    let macros = super::ordered::macros(job, &before);
    names_of.extend(macros.iter().cloned());
    let mut users_of: BTreeSet<PathBuf> = BTreeSet::new();
    let mut all: BTreeSet<(Closed, (&str, Vec<String>))> = BTreeSet::new();
    let nodes = before.nodes().filter(|it| it.scope.start == 0);
    for owner in nodes.filter(|it| crates.contains(it.identity.as_str())) {
        let krate = owner.identity.as_str();
        let own = &owner.module.segments;
        let Some(text) = before.text(&owner.file) else {
            continue;
        };
        let is_near = own.starts_with(&old.module.segments) && has_narrow;
        let has_name = names_of.iter().any(|it| text.contains(it.as_str()));
        if !(paths.has(own) || is_near || has_name) {
            continue;
        }
        let modules = before.top(owner).map_or(Vec::new(), |it| it.siblings());
        let tree = unwrapped(&text, owner.edition).tree;
        let code = names(tree.syntax(), &|it| it.starts_with(char::is_uppercase));
        let mut seen: BTreeSet<(Vec<String>, u8, usize)> = BTreeSet::new();
        // `crate::a::helper()` in a macro is a path of whoever calls that.
        let calls = code.used.iter().filter(|it| it.is_called(&code));
        let written = calls.flat_map(|it| {
            let place = module_at(&modules, it.places[0]);
            let written = place.map_or(Vec::new(), |place| before.written_by(place, it));
            written.into_iter().flat_map(|it| it.used)
        });
        let written: Vec<Used> = written.collect();
        let mut calls = code.used.iter().filter(|it| it.is_called(&code));
        let has_macro = calls.any(|it| {
            let place = module_at(&modules, it.places[0]);
            place.is_some_and(|place| {
                let mut inner = before.called_by(place, it).into_iter();
                inner.any(|(name, _)| {
                    let found = before.lookup(place, &name, MACRO);
                    found.iter().any(|it| paths.leads_in(it))
                })
            })
        });
        // `matches!` of the language can be one of the module after the move.
        let mut calls = code.used.iter().filter(|it| it.is_called(&code));
        let has_name = calls.any(|it| it.parts.len() == 1 && macros.contains(&it.parts[0]));
        if has_macro || has_name {
            users_of.insert(owner.file.clone());
        }
        let mut called: BTreeSet<(String, usize)> = BTreeSet::new();
        for one in code.members.iter().filter(|_| has_narrow) {
            let Some(place) = module_at(&modules, one.at) else {
                continue;
            };
            let by_block = one.around.stars.iter().map(|it| &code.stars[*it]);
            let by_block = by_block.map(|it| (it.parts.as_slice(), it.is_global));
            if one.around.stars.is_empty() && !called.insert((one.name.clone(), place.index())) {
                continue;
            }
            let user = paths.after(place.module());
            let users = after.places(&owner.identity, &user);
            let stars = place.scope().uses.iter().filter(|it| it.local.is_none());
            let stars = stars.map(|it| (it.parts.as_slice(), it.is_global));
            for star in stars.chain(by_block) {
                let leads = before.follow(place, star.0, star.1, TYPE);
                if !leads.iter().any(|it| paths.leads_in(it)) {
                    continue;
                }
                let traits = traits_by(&before, place, star, &one.name).into_iter();
                let own = traits.filter_map(|(_, it, _)| declared(&paths, &it, place));
                let own = own.filter(|it| is_closed(&after, (it, false), &users));
                all.extend(own.map(|it| (it, (krate, user.clone()))));
            }
        }
        for used in code.used.iter().chain(&code.by_import).chain(&written) {
            let Some(place) = module_at(&modules, used.places[0]) else {
                continue;
            };
            let Some(mut used) = used.outside(place.module().len() - own.len()) else {
                continue;
            };
            // `use crate::*;` in a block brings the first name.
            let how = (&used.around, code.stars.as_slice());
            let whole = match used.is_global || used.imported > 0 {
                true => None,
                false => by_block(&before, place, how, &used.parts),
            };
            if let Some((parts, is_global)) = whole {
                (used.parts, used.is_global) = (parts, is_global);
            }
            if !seen.insert((used.parts.clone(), used.kinds, place.index())) {
                continue;
            }
            let user = paths.after(place.module());
            let users = after.places(&owner.identity, &user);
            for end in 1..=used.parts.len() {
                let kinds = match end {
                    _ if end < used.parts.len() => TYPE,
                    1 => used.kinds,
                    _ => used.last,
                };
                let parts = &used.parts[..end];
                let leads =
                    |world: &World, place: &Place, parts: &[String], kinds: u8| match used.role {
                        Role::Import => world.follow(place, parts, used.is_global, kinds),
                        _ => world.follow_in_code(place, parts, used.is_global, kinds),
                    };
                let there = paths.path(parts, place.module());
                for it in leads(&before, place, parts, kinds) {
                    if paths.leads_in(&it) {
                        users_of.insert(owner.file.clone());
                    }
                    let key = paths.key(&it.target.key());
                    let has_it = |user: &Place| {
                        let mut all = leads(&after, user, &there, kinds).into_iter();
                        all.any(|it| it.target.key() == key)
                    };
                    if users.iter().all(has_it) {
                        continue;
                    }
                    let own = declared(&paths, &it, place);
                    // The path of the module itself goes through others now.
                    let is_itself = |it: &Closed| {
                        paths.is.split_last() == Some((&it.name, it.module.as_slice()))
                    };
                    let own = own.filter(|it| is_closed(&after, (it, is_itself(it)), &users));
                    all.extend(own.map(|it| (it, (krate, user.clone()))));
                    // `pub(super) use deep::open;` on the way
                    let (name, above) = (&there[there.len() - 1], &there[..there.len() - 1]);
                    for one in users.iter().filter(|_| !above.is_empty()) {
                        let shown = leads(&after, one, above, TYPE).into_iter();
                        let shown = shown.filter_map(|it| shown_by(&after, &it, name, one));
                        all.extend(shown.map(|it| (it, (krate, user.clone()))));
                    }
                }
            }
        }
    }
    let of = |(krate, module): (&str, Vec<String>)| {
        let mut own = job.plan.from.iter();
        let mut user = own.find(|it| it.identity == krate).unwrap_or(old).clone();
        let homes = after.places(krate, &module);
        if let Some(home) = homes.first() {
            user.file = home.file.owner.file.clone();
        }
        user.module.segments = module;
        user
    };
    Near {
        closed: all.into_iter().map(|(it, user)| (it, of(user))).collect(),
        users: users_of,
    }
}

/// The import with a visibility by which a module shows that name, when it is closed to `user`.
fn shown_by(after: &World, it: &Found, name: &str, user: &Place) -> Option<Closed> {
    let Target::Module(home) = &it.target else {
        return None;
    };
    let mut uses = home.scope().uses.iter();
    let is_it = uses.any(|it| {
        let is_open = || after.is_open(it.visibility.as_deref(), home, user);
        it.local.as_deref() == Some(name) && it.visibility.is_some() && !is_open()
    });
    (is_it && home.krate() == user.krate()).then(|| Closed {
        module: home.module().to_vec(),
        name: name.to_string(),
        kinds: u8::MAX,
        is_shown: false,
    })
}

/// The item that something leads to, as the move leaves it. `None` for one of another crate.
fn declared(paths: &Paths, it: &Found, user: &Place) -> Option<Closed> {
    let (home, name, kinds) = match &it.target {
        Target::Item(home, index) | Target::Variant(home, index, _) => {
            let item = &home.scope().items[*index];
            (home, item.name.clone(), item.kinds)
        }
        Target::Module(home) => (home, home.module().last()?.clone(), TYPE),
        Target::Other(_) => return None,
    };
    let mut module = paths.after(home.module());
    if matches!(it.target, Target::Module(_)) {
        module.pop();
    }
    (home.krate() == user.krate()).then_some(Closed {
        module,
        name,
        kinds,
        is_shown: false,
    })
}

/// Whether one of the modules cannot name it. With `is_way` it cannot be closed on the way there either.
fn is_closed(after: &World, (it, is_way): (&Closed, bool), users: &[Place]) -> bool {
    let krate = users.first().map_or("", |it| it.krate());
    let is_shut = |module: &[String], name: &str, kinds: u8| {
        after.places(krate, module).iter().any(|home| {
            let items = home.scope().items.iter();
            let mut own = items.filter(|one| one.name == name && one.kinds & kinds != 0);
            own.any(|one| {
                let is_open = |user| after.is_open(one.visibility.as_deref(), home, user);
                !users.iter().all(is_open)
            })
        })
    };
    let mut way = 0..it.module.len();
    is_shut(&it.module, &it.name, it.kinds)
        || (is_way && way.any(|end| is_shut(&it.module[..end], &it.module[end], TYPE)))
}
