/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! An item of a module that goes to another one, with the code that uses it.

use super::arrive::{Arrived, Shape, arrive};
use super::callers::methods::Calls;
use super::callers::{Callers, Hole};
use super::execute::{Job, Written};
use super::globs::Moved;
use super::item::{cut, display, lines_of, resolve_type_def, with_item};
use super::macros;
use super::needs::Doubt;
use super::visibility;
use super::world::{MACRO, Named, TYPE, Target, World, scopes};
use crate::signature::{position_at, references};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

pub(super) async fn moved(job: &Job<'_>) -> Result<Written> {
    let plan = job.plan;
    let (graph, from, to) = (&plan.graph, &plan.from, &plan.to);
    let (start, end) = lines_of(job);
    let (mut rest, _) = cut(job.source, start, end);
    let below = job.source.lines().skip(end as usize);
    let is_left = !super::rust_syntax::without_mark(&rest).trim().is_empty();
    if is_left && below.into_iter().all(|it| it.trim().is_empty()) {
        let ending = if rest.contains("\r\n") { "\r\n" } else { "\n" };
        rest.truncate(rest.trim_end().len());
        rest.push_str(ending);
    }
    let gone = end - start + 1;
    let target = super::own_uses::text(job)?;
    let arrived = arrived(job, &target, job.end).await?;
    let mut written = Written {
        problems: arrived.problems,
        traits: arrived.traits,
        went_by: arrived.went_by,
        macros: arrived.macros,
        guesses: arrived.guesses,
        levels: arrived.levels,
        ..Written::default()
    };
    let mut notes = arrived.notes;
    // Others have it by its new module, which has some of its conditions.
    let mut conditions = arrived.conditions.clone();
    conditions.extend(
        plan.added
            .iter()
            .take(1)
            .flat_map(|it| it.conditions.clone()),
    );
    // What a file calls by another name goes by the line that gives it, and that one is among the
    // rest. The file is checked with the others.
    let (refs, by_other_name) = crate::signature::split_other_names(job.refs.clone(), &job.name)?;
    let by_file = job.refs_by_file(refs, gone);
    written.users.extend(by_star(job, &written.went_by));
    let shown = Moved::with(
        graph,
        (from, to),
        &job.name,
        (job.source, job.line),
        (&conditions, &plan.added),
    );
    let how = (arrived.shape, conditions.as_slice());
    // An exported macro is no thing of its module.
    let shown = shown.filter(|_| !arrived.shape.is_exported);
    // The analyzer does not know the code that is for other builds.
    let is_used = !by_file.is_empty() || callers(job, how, shown.as_ref()).is_used(job.file, &rest);
    let calls = calls(job).await?;
    // The code of a macro stands where that is called, and that has not moved.
    let is_rules = arrived.shape.kinds == MACRO;
    let meant = match is_rules {
        true => None,
        false => Some(super::fields::meant(job).await),
    };
    written.item = placed(job, arrived.item, is_used, &mut notes);
    let whole = with_item(&arrived.target, &written.item, job.source, job.edition);
    let texts = [(job.file, rest), (job.target, whole)];
    written.texts = BTreeMap::from(texts.map(|(file, text)| (file.to_path_buf(), text)));
    let called = display(job.root, job.target);
    let notes = notes.into_iter().map(|it| format!("{called}: {it}"));
    written.notes.extend(notes);

    let hole = Hole {
        file: job.file,
        start,
        lines: gone,
    };
    let callers = callers(job, how, shown.as_ref());
    let listed = callers.listed(&by_file, &hole, &mut written.texts)?;
    written.unmatched = listed.unmatched;
    written.notes.extend(listed.notes);
    written.problems.extend(listed.problems);
    super::opened::for_the_item(job, &arrived.closed, &mut written);
    let is_macro = arrived.shape.kinds == MACRO && !arrived.shape.is_exported;
    if is_macro {
        let module = graph.caller_spelling(from, to)?;
        macros::take_along(job, &arrived.conditions, &module, &mut written);
    }
    let before = written.texts.clone();
    let mut followed = callers.follow(&mut written.texts, &listed.bare)?;
    if followed.is_closed && !is_macro {
        let mut texts = before.clone();
        let owners = followed.owners.iter().chain(from).collect::<Vec<_>>();
        let notes = super::opened::way_to(job, &mut texts, &to[0], &owners);
        if !notes.is_empty() {
            let again = callers.follow(&mut texts, &listed.bare)?;
            if again.problems.len() < followed.problems.len() || !again.is_closed {
                (written.texts, followed) = (texts, again);
                written.notes.extend(notes);
            }
        }
    }
    let shown = (is_macro && !followed.problems.is_empty()).then_some(before);
    let conditions = arrived.conditions.as_slice();
    let shown = shown.and_then(|it| macros::shown(job, conditions, &written.item, it));
    if let Some(mut texts) = shown {
        let again = callers.follow(&mut texts, &listed.bare)?;
        if again.problems.len() < followed.problems.len() {
            (written.texts, followed) = (texts, again);
            let why = "others cannot have it by its place";
            let line = format!("{called}: added `pub(crate) use {};`: {why}", job.name);
            written.notes.push(line);
        }
    }
    callers.methods(&calls, &mut written.texts, &mut followed);
    callers.clashes(arrived.shape.kinds, &written.texts, &mut followed, true);
    callers.documentation(&calls, &mut written.texts, &mut followed);
    callers.lost_links(&written.item, &written.texts, &mut followed);
    written.others = followed.others;
    written.notes.extend(followed.notes);
    written.problems.extend(followed.problems);
    let users: BTreeSet<_> = followed.users.into_iter().chain(by_other_name).collect();
    let changed = &written.texts;
    let users = users.into_iter().filter(|it| !changed.contains_key(it));
    written.users.extend(users);
    if arrived.shape.is_exported {
        let name = format!("{}::{}", from[0].module.krate, job.name);
        written.had_by = Some(format!("`{name}`, as before"));
    } else if is_macro && !macros::is_shown(job, &written) {
        written.had_by = Some("its place in the crate".to_string());
    }
    super::fields::open_known(job, &mut written);
    if let Some(meant) = meant {
        super::fields::open_own(job, meant, &mut written);
    }
    super::opened::seen(job, &mut written);
    included(job, &mut written);
    let denied = super::lints::unsafe_code(job, &written);
    written.problems.extend(denied);
    declare(job, &mut written)?;
    Ok(written)
}

/// The new module, whose text is `target`, with the item down to the line `end`, and with what that
/// needs.
pub(super) async fn arrived(job: &Job<'_>, target: &str, end: u32) -> Result<Arrived> {
    let both = (job.called(job.file), job.called(job.target));
    let lines = (job.name.as_str(), job.start, job.line, end);
    let mut different = BTreeSet::new();
    loop {
        let arrived = arrive(
            job.plan,
            (job.file, job.source),
            (job.target, target),
            lines,
            (&both.0, &both.1),
            &different,
        )?;
        let known = different.len();
        different.extend(different_names(job, &arrived.doubts).await);
        if different.len() == known {
            return Ok(arrived);
        }
    }
}

/// The files of the modules that the item `went_by` with a star. Their imports can be spare now.
fn by_star(job: &Job, went_by: &[String]) -> Vec<PathBuf> {
    let graph = &job.plan.graph;
    let world = World::new(graph, BTreeMap::new(), &[]);
    let owner = &job.plan.from[0];
    let places = world.places(&owner.identity, &owner.module.segments);
    let Some(old) = places.iter().find(|it| it.file.owner.file == job.file) else {
        return Vec::new();
    };
    let stars = old.scope().uses.iter().filter(|it| {
        let is_star = it.local.is_none() && it.visibility.is_none();
        is_star && went_by.contains(&it.parts.join("::"))
    });
    let found = stars.flat_map(|it| world.follow(old, &it.parts, it.is_global, TYPE));
    let files = found.filter_map(|it| match it.target {
        Target::Module(it) => Some(it.file.owner.file.clone()),
        _ => None,
    });
    let files = files.filter(|it| it != job.file && it != job.target);
    files.collect()
}

/// Looks at the programs that take one of the two files in with `include!`. They have none of its
/// crate, and cannot have the item from another file.
fn included(job: &Job, written: &mut Written) {
    let graph = &job.plan.graph;
    let is_letter = |it: char| it.is_alphanumeric() || it == '_';
    for (including, file) in super::programs::shared::included_files(graph) {
        if file != job.file && file != job.target {
            continue;
        }
        let crates: BTreeSet<&str> = graph
            .of_file(&including)
            .map(|it| it.identity.as_str())
            .collect();
        let mut own = graph.nodes.iter().filter(|it| {
            let is_one = it.file != job.file && it.file != job.target;
            is_one && crates.contains(it.identity.as_str())
        });
        let user = own.find(|it| {
            let text = graph.disk.text(&it.file).unwrap_or_default();
            text.split(|it| !is_letter(it)).any(|it| it == job.name)
        });
        if let Some(user) = user.filter(|_| file == job.file) {
            written.problems.push(format!(
                "{} takes {} in with `include!`, and {} uses `{}`: it cannot have that from {}",
                job.called(&including),
                job.called(&file),
                job.called(&user.file),
                job.name,
                job.called(job.target)
            ));
        }
        written.users.push(including);
    }
}

/// The files that can have the item, as they are now. It gets these conditions.
pub(super) fn callers<'c>(
    job: &'c Job<'_>,
    (shape, conditions): (Shape, &'c [String]),
    shown: Option<&'c Moved<'c>>,
) -> Callers<'c> {
    let plan = job.plan;
    Callers {
        graph: &plan.graph,
        root: job.root,
        from: &plan.from,
        to: &plan.to,
        name: &job.name,
        shape,
        conditions,
        before: plan.before(),
        added: &plan.added,
        shown,
        known: Default::default(),
        macros: Default::default(),
        later: plan.later.as_ref(),
    }
}

/// The most functions of a trait whose calls are looked for.
const MOST_CALLS: usize = 40;

/// Where the functions of the trait that moves are called.
async fn calls(job: &Job<'_>) -> Result<Calls> {
    let modules = scopes(job.source, &[], job.edition);
    let items = modules.iter().flat_map(|it| &it.items);
    let is_it = |it: &&Named| {
        let line = position_at(job.source, it.span.end).map_or(0, |(line, _)| line);
        it.name == job.name && (job.line..=job.end).contains(&line)
    };
    let members = items.filter(is_it).flat_map(|it| &it.members);
    let mut calls = Calls {
        members: members.clone().map(|(name, _)| name.clone()).collect(),
        ..Calls::default()
    };
    let found = &mut calls.places;
    for (name, at) in members.take(MOST_CALLS) {
        let (line, column) = position_at(job.source, *at)?;
        let ask = || references(job.remote, job.root, job.file, line, column);
        let refs = job
            .budget
            .run_on_index("finding the calls of its methods", ask);
        let refs = refs
            .await
            .with_context(|| format!("cannot find the uses of `{name}`; nothing was planned"))?;
        for (path, line, column) in refs {
            let is_inside = path == job.file && (job.start..=job.end).contains(&line);
            if !is_inside {
                found.entry(path).or_default().push((line, column));
            }
        }
    }
    Ok(calls)
}

/// Those of the doubtful names that the analyzer takes for different things.
async fn different_names(job: &Job<'_>, doubts: &[Doubt]) -> Vec<String> {
    let mut names = Vec::new();
    for doubt in doubts {
        let both = [
            (job.file, job.source, doubt.places.0),
            (job.target, job.plan.target_text.as_str(), doubt.places.1),
        ];
        let mut found = Vec::new();
        for (file, text, at) in both {
            let place = crate::signature::position_at(text, at).unwrap_or_default();
            let query = resolve_type_def(job.remote, job.root, file, place);
            let query = async { Ok(query.await) };
            let known = job.budget.run("comparing names", query).await;
            found.push(known.ok().flatten());
        }
        if found[0].is_none() || found[0] != found[1] {
            names.push(doubt.name.clone());
        }
    }
    names
}

/// The item with the visibility that those who use it need.
pub(super) fn placed(
    job: &Job<'_>,
    item: String,
    is_used: bool,
    notes: &mut Vec<String>,
) -> String {
    let (from, to) = (&job.plan.from[0].module, &job.plan.to[0].module);
    let is_child =
        to.segments.len() == from.segments.len() + 1 && to.segments.starts_with(&from.segments);
    if is_child {
        return super::child::for_child(&item, job.edition);
    }
    let modules = (from.segments.as_slice(), to.segments.as_slice());
    let mut item = item;
    if let Some(wider) = visibility::elsewhere(&item, modules, is_used, job.edition) {
        item = wider;
        notes.push(format!(
            "`{}` is now `pub(crate)`: `super` is another module there",
            job.name
        ));
    }
    // It stays private in its new module, and the others could not name it (#1933).
    let word = visibility::for_module(modules.1, modules.0);
    let wider = visibility::with_visibility(&item, word, job.edition).filter(|_| is_used);
    if let Some(wider) = wider {
        item = wider;
        notes.push(format!(
            "`{}` is now `{word}`: other modules still use it",
            job.name
        ));
    }
    item
}

/// Declares the new module, as the last thing: the imports before it keep their places.
pub(super) fn declare(job: &Job, written: &mut Written) -> Result<()> {
    if let Some(parent) = &job.plan.new_module_parent {
        let macros = written.macros.as_slice();
        job.plan.declare(&mut written.texts, job.target, macros)?;
        written.created = Some((job.called(job.target), job.called(parent)));
        let conditions = job.plan.added.iter().take(1).flat_map(|it| &it.conditions);
        let conditions: Vec<&str> = conditions.map(String::as_str).collect();
        if !conditions.is_empty() {
            let name = job.plan.to[0].module.segments.last();
            let name = name.map_or("", String::as_str);
            written.notes.push(format!(
                "{}: `mod {name};` has {}, as the old module does",
                job.called(parent),
                conditions.join(" ")
            ));
        }
    }
    macros::put_before(job, written);
    let conditions = scopes(&written.item, &[], job.edition);
    let conditions = conditions.iter().flat_map(|it| &it.items).take(1);
    let conditions: Vec<String> = conditions
        .flat_map(|it| {
            super::world::conditions(&it.attributes)
                .cloned()
                .collect::<Vec<_>>()
        })
        .collect();
    macros::called_above(job, &conditions, written);
    super::macro_order::told(job, written);
    Ok(())
}
