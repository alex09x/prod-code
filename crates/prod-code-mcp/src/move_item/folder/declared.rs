/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The documentation above `mod b;`, which goes to the new parent with that line. Its links go by the
//! names of the module around them.

use super::paths::Paths;
use crate::move_item::callers::doc_links::links;
use crate::move_item::callers::doc_text::pages;
use crate::move_item::execute::{Job, Written};
use crate::move_item::needs::{by_path, declared, keys, path_for};
use crate::move_item::rust_syntax::{range, unwrapped};
use crate::move_item::world::Found;
use ra_ap_syntax::{AstNode, ast};
use std::collections::BTreeSet;

/// Writes the paths of the links there that lead on from the old parent alone.
pub(super) fn relinked(job: &Job, written: &mut Written) {
    let (paths, before) = (Paths::of(job), job.plan.before());
    let from = &job.plan.from[0];
    let olds = before.places(&from.identity, &from.module.segments);
    let Some(old) = olds.iter().find(|it| it.file.owner.file == from.file) else {
        return;
    };
    let was = |parts: &[String]| before.follow_in_code(old, parts, false, u8::MAX);
    let path = |_: &str, it: &Found| {
        let path = declared(&it.target)?;
        let parts: Vec<String> = path.split("::").map(String::from).collect();
        Some(paths.path(&parts, &[]).join("::"))
    };
    let mut seen = BTreeSet::new();
    for to in job.plan.to.iter().filter(|it| seen.insert(&it.file)) {
        let after = job.plan.after(&written.texts);
        let homes = after.places(&to.identity, &to.module.segments);
        let Some(home) = homes.iter().find(|it| it.file.owner.file == to.file) else {
            continue;
        };
        let (text, edition) = (home.file.text.to_string(), home.file.edition);
        let mut items = home.scope().items.iter();
        let own = items.find(|it| it.is_module && it.name == job.name);
        let tree = unwrapped(&text, edition).tree;
        let mut modules = tree.syntax().descendants().filter_map(ast::Module::cast);
        let own = own.and_then(|own| modules.find(|it| range(it.syntax()).end == own.span.end));
        let Some(span) = own.map(|it| range(it.syntax())) else {
            continue;
        };
        let stays = |parts: &[String], was: &[Found]| {
            let is = after.follow_in_code(home, parts, false, u8::MAX);
            let was = keys(was)
                .iter()
                .map(|it| paths.key(it))
                .collect::<BTreeSet<_>>();
            was == keys(&is)
        };
        let lines = &text[span.clone()];
        let all = pages(lines, edition).into_iter();
        let edits = all.flat_map(|page| links(lines, &page)).filter_map(|link| {
            let path = path_for(&lines[link.path.clone()], &was, &stays, &path)?;
            Some(by_path(link, path))
        });
        let mut edits: Vec<_> = edits.collect();
        edits.sort_by_key(|(it, _)| std::cmp::Reverse(it.start));
        if edits.is_empty() {
            continue;
        }
        let mut out = text.clone();
        for (it, by) in edits {
            out.replace_range(span.start + it.start..span.start + it.end, &by);
        }
        written.texts.insert(to.file.clone(), out);
    }
}
