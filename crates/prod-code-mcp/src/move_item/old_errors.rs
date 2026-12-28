/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Errors that the item had before the move, and goes on having.

use super::check::Finding;
use super::execute::{Job, Written};
use super::world::scopes;
use crate::signature::offset_of;

/// Takes the errors out of `found` that the item had already in its old place, and gives them as they
/// were there.
pub(super) async fn with_old_errors(
    job: &Job<'_>,
    written: &Written,
    found: &mut Vec<Finding>,
) -> Vec<Finding> {
    let lines = written.lines_of_item(job.target);
    let (first, item) = (lines.start, written.item.replace('\r', ""));
    let is_inside = |it: &Finding| it.is_error && it.file == job.target && lines.contains(&it.line);
    // `use gone::Thing;` leads nowhere in the old file either.
    let text = written.texts.get(job.target).cloned().unwrap_or_default();
    let scopes = scopes(&text, &[], job.edition);
    let uses = scopes.iter().flat_map(|it| &it.uses);
    let is_carried = |it: &Finding| {
        let at = offset_of(&text, it.line, it.column).filter(|_| it.file == job.target);
        at.is_some_and(|at| {
            let mut own = uses.clone().filter(|one| one.span.contains(&at));
            own.any(|it| !job.plan.target_text.contains(&text[it.span.clone()]))
        })
    };
    let is_carried = |it: &Finding| it.is_error && is_carried(it);
    if !found.iter().any(|it| is_inside(it) || is_carried(it)) {
        return Vec::new();
    }
    let file = [job.file.to_path_buf()];
    let known = job.budget.known(job.remote, job.root, &file).await;
    let mut known = known.unwrap_or_default();
    known.retain(|it| it.is_error);
    // The lines of the item as they were, each with the one that it is now.
    let was: Vec<&str> = job.source.lines().skip(job.start as usize - 1).collect();
    let is: Vec<&str> = item.lines().collect();
    let was = &was[..was.len().min((job.end + 1 - job.start) as usize)];
    let mut old = Vec::new();
    found.retain(|it| {
        if is_carried(it) {
            let is_same = |one: &Finding| (&one.code, &one.message) == (&it.code, &it.message);
            let near = known.iter().position(is_same);
            old.extend(near.map(|near| known.remove(near)));
            return near.is_none();
        }
        if !is_inside(it) {
            return true;
        }
        let index = (it.line - first) as usize;
        let line = is.get(index).map_or("", |it| it.trim());
        // Lines that have come above it or have gone move it by some.
        let near = known.iter().position(|one| {
            let same = one.line.checked_sub(job.start).map(|it| it as usize);
            let own = same.and_then(|it| was.get(it)).map(|it| it.trim());
            let is_same = own == Some(line) || same == Some(index);
            is_same && (&one.code, &one.message) == (&it.code, &it.message)
        });
        match near {
            Some(near) => {
                old.push(known.remove(near));
                false
            }
            None => true,
        }
    });
    old
}
