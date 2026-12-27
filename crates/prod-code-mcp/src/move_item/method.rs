/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A method that goes to an `impl` of its type in another module.

use super::block::{Old, with_method};
use super::execute::{Job, Written};
use anyhow::{Context, Result};
use std::collections::BTreeMap;

/// Moves the method out of the block `of`. Whoever calls it does so by its type, and stays as it is.
pub(super) async fn moved(job: &Job<'_>, of: Old) -> Result<Written> {
    let plan = job.plan;
    let mut there = plan.to.iter().map(|it| &it.identity);
    anyhow::ensure!(
        !of.is_of_trait,
        "`{}` is a part of the `impl` of a trait for `{}`, and that has to have all of them; nothing \
         was written",
        job.name,
        of.owner
    );
    anyhow::ensure!(
        there.any(|it| *it == plan.from[0].identity),
        "`{}` belongs to `impl {}`; move it to another type with `code_move_method` \
         (`prod-code move-method <file> <line> <col>` with `--to-param <name>` for a method, \
         `--to-type <Type>` for an associated function)",
        job.name,
        of.owner
    );
    let arrived = super::whole::arrived(job, &plan.target_text, job.end).await?;
    let meant = super::fields::meant(job).await;
    let block = arrived
        .block
        .context("the method has no `impl` around it")?;
    let span = super::item::first_of(job.source, job.start)
        ..super::item::first_of(job.source, job.end + 1);
    let span = (span.start, span.end);
    let (start, end) = crate::move_method::cut_from_impl(job.source, of.places, span);
    let source = [&job.source[..start], &job.source[end..]].concat();
    let mut notes = arrived.notes;
    let item = super::whole::placed(job, arrived.item, true, &mut notes);
    let target = with_method(&arrived.target, &block, (&item, job.source), job.edition);
    let texts = [(job.file, source), (job.target, target)];
    let texts = texts.map(|(file, text)| (file.to_path_buf(), text));
    let mut written = Written {
        texts: BTreeMap::from(texts),
        item,
        problems: arrived.problems,
        traits: arrived.traits,
        went_by: arrived.went_by,
        had_by: Some("its type, as before".to_string()),
        macros: arrived.macros,
        guesses: arrived.guesses,
        ..Written::default()
    };
    super::opened::for_the_item(job, &arrived.closed, &mut written);
    super::fields::open_own(job, meant, &mut written);
    super::opened::seen(job, &mut written);
    let called = job.called(job.target);
    let notes = notes.into_iter().map(|it| format!("{called}: {it}"));
    written.notes.extend(notes);
    let (refs, by_other_name) = crate::signature::split_other_names(job.refs.clone(), &job.name)?;
    written.users = job.refs_by_file(refs, 0).into_keys().collect();
    written.users.extend(by_other_name);
    super::whole::declare(job, &mut written)?;
    Ok(written)
}
