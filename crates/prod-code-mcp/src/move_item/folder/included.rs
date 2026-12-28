/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Code that a file takes in with `include!`. It is code of the module there, and it has no crate that
//! would tell so.

use super::paths::Paths;
use super::reach::modules;
use crate::move_item::execute::{Job, Written};
use crate::move_item::needs::{Names, names};
use crate::move_item::ownership::normalize;
use crate::move_item::rust_syntax::unwrapped;
use crate::move_item::world::{Place, TYPE, World};
use ra_ap_syntax::AstNode;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The code of a file that the module `index` of another one takes in.
pub(super) struct Included {
    pub file: PathBuf,
    pub index: usize,
    pub code: Names,
}

/// What the file, as it was, takes in among its items.
pub(super) fn of(before: &World, file: &Path) -> Vec<Included> {
    let folder = file.parent().unwrap_or(file);
    let own = modules(before, file);
    let all = own.iter().flat_map(|place| {
        let files = place
            .scope()
            .included
            .iter()
            .map(|it| normalize(&folder.join(it)));
        let found = files.filter_map(|file| {
            let text = before.text(&file)?;
            let tree = unwrapped(&text, place.file.edition).tree;
            Some(Included {
                code: names(tree.syntax(), &|it| it.starts_with(char::is_uppercase)),
                index: place.index(),
                file,
            })
        });
        found.collect::<Vec<_>>()
    });
    all.collect()
}

/// Tells of such code whose paths would no longer lead where they do.
pub(super) fn told(job: &Job, written: &mut Written) {
    let paths = Paths::of(job);
    let before = job.plan.before();
    let moved: BTreeSet<PathBuf> = job.plan.moved().into_iter().map(|(_, old)| old).collect();
    let files = before.nodes().filter(|it| it.scope.start == 0);
    let files: BTreeSet<&PathBuf> = files.map(|it| &it.file).collect();
    for file in files {
        let text = before.text(file).unwrap_or_default();
        if !text.contains("include!") {
            continue;
        }
        let own = modules(&before, file);
        for it in of(&before, file) {
            if before.nodes_of(&it.file).next().is_some() {
                continue;
            }
            let (called, by) = (job.called(&it.file), job.called(file));
            if moved.contains(file) {
                let leads_out = it.code.used.iter().any(|used| {
                    let supers = used.parts.iter().take_while(|it| *it == "super").count();
                    let inside = own[it.index].module().len() + used.depth;
                    inside < paths.was.len() + supers
                });
                if leads_out {
                    written.problems.push(format!(
                        "{called} is code that {by} takes in with `include!`, and its paths with `super` \
                         would lead to something else: write them from `crate` on first"
                    ));
                }
            } else if it
                .code
                .used
                .iter()
                .any(|used| names_module(&paths, &before, &own[it.index], &used.parts))
            {
                written.problems.push(format!(
                    "{called} uses `{}`, and {by} takes it in with `include!`: change it there first",
                    job.name
                ));
            }
        }
    }
}

/// Whether the path goes by the module.
fn names_module(paths: &Paths, before: &World, place: &Place, parts: &[String]) -> bool {
    (1..=parts.len()).any(|end| {
        let kinds = if end < parts.len() { TYPE } else { u8::MAX };
        let found = before.follow_in_code(place, &parts[..end], false, kinds);
        found.iter().any(|it| paths.leads_in(it))
    })
}
