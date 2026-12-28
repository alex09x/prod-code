/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The code that means another crate by the name of the module, and has the module by that name after the
//! move: `log::info` beside the new `mod log;`. It says `::log::info` from then on.

use super::paths::Paths;
use super::reach::modules;
use crate::move_item::callers::stars::by_star;
use crate::move_item::execute::{Job, Written};
use crate::move_item::needs::{Role, names};
use crate::move_item::rust_syntax::unwrapped;
use crate::move_item::world::{TYPE, Target, module_at};
use ra_ap_syntax::{AstNode, Edition};
use std::collections::BTreeSet;

pub(super) fn respelled(job: &Job, written: &mut Written) {
    let paths = Paths::of(job);
    let (before, after) = (job.plan.before(), job.plan.after(&written.texts));
    let identity = &job.plan.to[0].identity;
    let own = after.places(identity, &paths.is).into_iter();
    let own: BTreeSet<String> = own.map(|it| Target::Module(it).key()).collect();
    let nodes = after.nodes().filter(|it| it.scope.start == 0);
    let mut changed = Vec::new();
    for owner in nodes.filter(|it| it.identity == *identity) {
        let text = after.text(&owner.file).unwrap_or_default();
        if !text.contains(&format!("{}::", job.name)) {
            continue;
        }
        let new = modules(&after, &owner.file);
        let old = modules(&before, job.plan.was_at(&owner.file));
        let tree = unwrapped(&text, owner.edition).tree;
        let mut places = BTreeSet::new();
        let code = names(tree.syntax(), &|_| false);
        for used in &code.used {
            let is_import = used.role == Role::Import;
            // In the edition of 2015 an import begins in the root of the crate.
            let is_global = used.is_global || is_import && owner.edition == Edition::Edition2015;
            let is_head = used.parts.len() > 1 || is_import;
            if is_global || used.imported > 0 || !is_head || used.parts[0] != job.name {
                continue;
            }
            let Some(is) = module_at(&new, used.places[0]) else {
                continue;
            };
            let there = after.lookup(is, &job.name, TYPE);
            let known = old.get(is.index());
            // `use super::*;` in a block brings it.
            let is_by_star = known.is_some_and(|it| {
                let how = (&used.around, code.stars.as_slice());
                !by_star(&before, it, how, (&job.name, TYPE)).is_empty()
            });
            if is_by_star {
                continue;
            }
            let known = known.map_or(Vec::new(), |it| before.lookup(it, &job.name, TYPE));
            // An import of the module itself says so.
            if known.is_empty() && there.iter().any(|it| own.contains(&it.target.key())) {
                places.insert(used.places[0]);
            }
        }
        if places.is_empty() {
            continue;
        }
        let called = job.called(&owner.file);
        if owner.edition == Edition::Edition2015 {
            written.problems.push(format!(
                "`{0}` in {called} is another crate, and the module `{0}` would take its place",
                job.name
            ));
            continue;
        }
        let mut out = text.to_string();
        for at in places.into_iter().rev() {
            out.insert_str(at, "::");
        }
        changed.push((
            owner.file.clone(),
            out,
            format!(
                "{called}: the crate `{0}` is `::{0}` there now, as the module has its name",
                job.name
            ),
        ));
    }
    for (file, text, note) in changed {
        written.texts.insert(file, text);
        written.notes.push(note);
    }
}
