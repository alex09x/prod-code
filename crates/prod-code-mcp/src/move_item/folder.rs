/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A module that goes to another parent with its files.

mod arriving;
mod closed;
mod declared;
mod hidden;
mod included;
mod members;
mod ordered;
mod paths;
mod private;
mod reach;
mod rebased;
mod restored;
mod unknown;

use super::arrive::Shape;
use super::budget::MoveBudget;
use super::check::{Checked, checked};
use super::execute::{Job, Written};
use super::fields::Meant;
use super::globs::Moved;
use super::ownership::{Disk, Graph, Owner};
use super::plan::{ItemPlan, Later};
use super::rust_syntax::{self, is_known};
use super::whole::callers;
use super::world::TYPE;
use crate::signature::{position_at, references};
use anyhow::{Context, Result};
pub(crate) use arriving::{arriving_imports, without_import};
pub(crate) use rebased::{literal, rebased};
use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

/// What goes, and the files as they are with it in its new place. Nobody else has followed it yet.
pub(crate) struct Folder<'f> {
    /// The crates as they are.
    pub graph: Graph,
    pub name: &'f str,
    /// The module above it, and the one above its new place, once for each crate that has them.
    pub from: Vec<Owner>,
    pub to: Vec<Owner>,
    /// Where its name stands in the declaration by the old one.
    pub declared_at: usize,
    /// Its files, each with its new place. That of the module itself is the first one.
    pub moves: &'f [(PathBuf, PathBuf)],
    /// The texts of the files that change, by their new places.
    pub texts: BTreeMap<PathBuf, String>,
}

/// What comes of it.
pub(crate) struct Followed {
    pub texts: BTreeMap<PathBuf, String>,
    pub notes: Vec<String>,
    /// Why it is wrong, by the sources and by the compiler.
    pub errors: Vec<String>,
    pub unchecked: Option<String>,
}

/// Lets everybody go on having the module, and the module what it had.
pub(crate) async fn move_folder(
    remote: SocketAddr,
    root: &Path,
    folder: Folder<'_>,
) -> Result<Followed> {
    let Folder {
        graph,
        name,
        from,
        to,
        declared_at,
        moves,
        texts,
    } = folder;
    let (file, target) = (from[0].file.clone(), moves[0].1.clone());
    let gone = moves.iter().map(|(old, _)| (old.clone(), None));
    let there = texts.iter();
    let there = there.map(|(file, text)| (file.clone(), Some(text.clone())));
    let disk = Disk::after(gone.chain(there));
    let later = Graph::load_from(disk, root, &from[0].file)?;
    let later = later.joined().with_macros();
    // The same modules in the files as they are now.
    let same = |it: &Owner| {
        let mut own = later.of_module(&it.identity, &it.module.segments);
        let own = own.find(|one| one.file == it.file).cloned();
        own.with_context(|| format!("`{}` is lost in the move", it.module.absolute()))
    };
    let to: Vec<Owner> = to.iter().map(same).collect::<Result<_>>()?;
    let source = rust_syntax::read(&file)?;
    let edition = from[0].edition;
    let (line, column) = position_at(&source, declared_at)?;
    let moved = moves.iter();
    let plan = ItemPlan {
        graph: graph.joined().with_macros(),
        from,
        to,
        parents: Vec::new(),
        new_module_parent: None,
        target_text: texts.get(&target).cloned().unwrap_or_default(),
        added: Vec::new(),
        later: Some(Later {
            graph: later,
            moved: moved.map(|(old, new)| (new.clone(), old.clone())).collect(),
        }),
    };
    let budget = MoveBudget::new();
    let job = Job {
        budget: &budget,
        remote,
        root,
        file: &file,
        target: &target,
        plan: &plan,
        source: &source,
        edition,
        name: name.to_string(),
        start: rust_syntax::item_start(&source, line, Some(name), edition),
        line,
        end: line,
        refs: Vec::new(),
    };
    let meant = super::fields::meant(&job).await;
    let mut written = followed(&job, texts, meant)?;
    unknown::told(&job, column, &mut written).await;
    // Nobody can check anything then, and an answer to that would never come.
    let failed = async {
        let ask = references(remote, root, &file, line, 1).await;
        let why = ask.map_err(|error| format!("{error:#}")).err();
        let is_failed = |it: &String| {
            let name = it.split("index of ").nth(1).unwrap_or_default();
            let behind = name.split_once(' ').map(|(_, it)| it);
            behind.is_some_and(|it| it.starts_with("failed: "))
        };
        match why.filter(is_failed) {
            Some(why) => why,
            None => std::future::pending().await,
        }
    };
    let checked = tokio::select! {
        checked = checked(&job, &mut written, true) => checked,
        why = failed => anyhow::bail!("nothing was written: {why}"),
    };
    let mut errors = std::mem::take(&mut written.problems);
    let unchecked = match checked {
        Ok(Checked {
            errors: found,
            unchecked,
        }) => {
            errors.extend(found);
            unchecked
        }
        Err(error) => Some(format!("{error:#}")),
    };
    Ok(Followed {
        texts: written.texts,
        notes: written.notes,
        errors,
        unchecked,
    })
}

/// What a world after the move calls the thing that one before it calls `key`.
pub(super) fn moved_key(job: &Job, key: &str) -> String {
    paths::Paths::of(job).key(key)
}

/// What the module asks of a build in its new place, and the one above it there does not.
fn own_conditions(job: &Job, texts: &BTreeMap<PathBuf, String>) -> Vec<String> {
    let (after, above) = (job.plan.after(texts), &job.plan.to[0]);
    let of = |module: &[String]| {
        let places = after.places(&above.identity, module).into_iter();
        let mut places = places.map(|it| after.conditions_of(&it));
        places.next().unwrap_or_default()
    };
    let known = of(&above.module.segments);
    let name = std::slice::from_ref(&job.name);
    let mut own = of(&[&above.module.segments, name].concat());
    own.retain(|it| is_known(it) && !known.contains(it));
    own
}

/// The files with everything that the sources tell.
fn followed(job: &Job, texts: BTreeMap<PathBuf, String>, meant: Meant) -> Result<Written> {
    let plan = job.plan;
    let mut written = Written {
        texts,
        ..Written::default()
    };
    let shape = Shape {
        kinds: TYPE,
        is_module: true,
        ..Shape::default()
    };
    let own = own_conditions(job, &written.texts);
    let shown = Moved::with(
        &plan.graph,
        (&plan.from, &plan.to),
        &job.name,
        (job.source, job.line),
        (&own, &[]),
    );
    let shown = shown.map(|it| it.along(plan.graph_after()));
    let callers = callers(job, (shape, &own), shown.as_ref());
    // Later on, the paths to the module itself begin with its name as well.
    hidden::respelled(job, &mut written);
    let known = written.texts.clone();
    let mut followed = callers.follow(&mut written.texts, &Default::default())?;
    if followed.is_closed {
        let mut texts = known;
        let users: Vec<&Owner> = followed.owners.iter().chain(&plan.from).collect();
        let mut home = plan.to[0].clone();
        home.module.segments.push(job.name.clone());
        let notes = super::opened::way_to(job, &mut texts, &home, &users);
        if !notes.is_empty() {
            let again = callers.follow(&mut texts, &Default::default())?;
            if again.problems.len() < followed.problems.len() || !again.is_closed {
                (written.texts, followed) = (texts, again);
                written.notes.extend(notes);
            }
        }
    }
    declared::relinked(job, &mut written);
    ordered::passed_on(job, &mut written);
    let near = closed::near(job, &written.texts);
    super::opened::for_users(job, &near.closed, &mut written);
    members::opened(job, &mut written);
    private::respelled(job, &near.users, &mut written);
    ordered::behind(job, &mut written);
    restored::restored(job, &near.users, &mut written);
    super::macro_order::told(job, &mut written);
    super::fields::open_own(job, meant, &mut written);
    super::opened::seen(job, &mut written);
    included::told(job, &mut written);
    callers.clashes(TYPE, &written.texts, &mut followed, true);
    callers.documentation(&Default::default(), &mut written.texts, &mut followed);
    callers.lost_links("", &written.texts, &mut followed);
    written.notes.extend(followed.notes);
    written.problems.extend(followed.problems);
    let denied = super::lints::unsafe_code(job, &written);
    written.problems.extend(denied);
    let is_old = |it: &PathBuf| plan.graph_after().of_file(it).next().is_none();
    let users = followed.users.into_iter().chain(near.users);
    written.users.extend(users.filter(|it| !is_old(it)));
    let mut seen = BTreeSet::new();
    written.notes.retain(|it| seen.insert(it.clone()));
    Ok(written)
}
