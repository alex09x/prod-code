/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a move of a declaration in JavaScript or TypeScript writes.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use super::files::{Files, Sources, sources};
use super::follow::Route;
use super::item::{self, Item};
use super::linked::Change;
use super::markup::{is_markup, loads};
use super::module::Module;
use super::read::{Problem, read};
use super::rewrite::Planner;
use super::view::View;
use crate::move_polyglot::edits::{marked, text_in};
use crate::move_polyglot::finish::Plan;
use crate::move_polyglot::specifiers::{display, extension};
use crate::parameter_object::Language;

fn unread(called: &str) -> impl FnOnce(Problem) -> anyhow::Error {
    let called = called.to_string();
    move |(_, why)| anyhow::anyhow!("cannot read {called} as code: {why}")
}

pub(in crate::move_polyglot) fn plan(
    root: &Path,
    old: &Path,
    new: &Path,
    place: (u32, u32),
) -> Result<Plan> {
    let (from, to) = (display(root, old), display(root, new));
    let text = text_in(old).with_context(|| format!("cannot read {from}"))?;
    let new_text = match new.exists() {
        true => Some(text_in(new).with_context(|| format!("cannot read {to}"))?),
        false => None,
    };
    let at = crate::signature::offset_of(&text, place.0, place.1.max(1));
    let at = at.with_context(|| format!("line {} is not in {from}", place.0))?;
    let item = read(&text, old, |source| item::at(source, &text, at, &from));
    let item = item.map_err(unread(&from))??;
    let mut sources = sources(root);
    for (file, text) in [(old, Some(&text)), (new, new_text.as_ref())] {
        can_take_part(root, &sources, file, text.map(String::as_str), &item)?;
    }
    if new_text.is_none() {
        sources.scripts.push(new.to_path_buf());
    }
    let files = Files::new(root, &sources);
    let before = View::new(&files);
    let route = Route {
        item: &item,
        old,
        new,
        files: &files,
    };
    let mut planner = Planner::new(root, &route, &before, &text);
    let mut texts = BTreeMap::new();
    let around = planner.around(&sources.scripts, &mut texts);
    planner.find_silent();
    let arrived = planner.new_file(new_text.as_deref(), &around)?;
    texts.insert(new.to_path_buf(), arrived);
    let left = planner.old_file(&around, &texts);
    texts.insert(old.to_path_buf(), left);
    planner.stars(&around, &mut texts);
    planner.entries(&mut texts);
    let (mut notes, mut problems) = (planner.notes, planner.problems);

    let after = View::after(&before, texts.clone());
    let change = Change {
        before: &before,
        after: &after,
        route: &route,
        root,
    };
    let mut asked: BTreeSet<PathBuf> = around.iter().cloned().collect();
    asked.extend(texts.keys().cloned());
    problems.extend(change.problems(&asked));
    let (sure, maybe) = change.in_loading(&texts.keys().cloned().collect());
    problems.extend(sure);
    notes.extend(maybe);
    notes.extend(change.acting(&asked));
    notes.extend(evaluated_early(&route, &before));
    let is_circle = |view: &View| view.takes(old, new) && view.takes(new, old);
    if is_circle(&after) && !is_circle(&before) {
        notes.push(format!("{from} and {to} import each other now"));
    }
    // A test can be in no settings of the compiler, which then knows no alias in it.
    let modules = texts.keys().flat_map(|file| {
        let module = after.module(file);
        let clauses = module.as_ref().as_ref().map(|it| it.clauses.as_slice());
        let modules = clauses
            .unwrap_or_default()
            .iter()
            .map(|it| it.module.clone());
        let modules = modules.filter(|it| files.find(file, it).is_some());
        modules.collect::<Vec<_>>()
    });
    let known = modules.collect();
    let untouched = around
        .into_iter()
        .filter(|it| !texts.contains_key(it) && !is_markup(it));
    Ok(Plan {
        member_of: None,
        moved_lines: lines_in(&text, &item.lines),
        name: item.name.clone(),
        notes,
        problems,
        untouched: untouched.collect(),
        known,
        texts: with_marks(texts),
    })
}

fn with_marks(texts: BTreeMap<PathBuf, String>) -> BTreeMap<PathBuf, String> {
    let texts = texts.into_iter();
    texts
        .map(|(file, text)| {
            let text = marked(&file, text);
            (file, text)
        })
        .collect()
}

fn lines_in(text: &str, range: &Range<usize>) -> usize {
    text[range.clone()].lines().count()
}

/// A value that the old file makes behind code that can have set something up for it. The new file
/// makes it when it is loaded.
fn evaluated_early(route: &Route, before: &View) -> Option<String> {
    let (item, old) = (route.item, before.module(route.old));
    let old = old.as_ref().as_ref().ok()?;
    let at = old.acts_at.filter(|at| *at < item.lines.start)?;
    let mut steps = old.steps.iter();
    let step = steps.find(|it| item.lines.contains(&it.at))?;
    let is_made = !(item.is_function || item.is_type || step.needs.is_empty());
    let place = crate::signature::position_at(&before.text(route.old), at).unwrap_or_default();
    is_made.then(|| {
        format!(
            "`{}` got its value behind the code at line {} of the old file. Now it gets it when the new \
             file is loaded, and that can be before",
            item.name, place.0
        )
    })
}

/// Whether a move can write `import` and `export` into `file`.
fn can_take_part(
    root: &Path,
    sources: &Sources,
    file: &Path,
    text: Option<&str>,
    item: &Item,
) -> Result<()> {
    let (called, path) = (display(root, file), file.to_string_lossy());
    let module = read(text.unwrap_or_default(), file, Module::of).map_err(unread(&called))?;
    let is_common_js = module.is_open || extension(&path) == ".cjs";
    ensure!(
        !(is_common_js && Language::of(file) == Some(Language::JavaScript)),
        "cannot move `{}`: {called} is a CommonJS module, and a move writes `import` and `export`",
        item.name
    );
    let is_plain = |page: &&PathBuf| {
        let text = text_in(page).unwrap_or_default();
        loads(&text, page, file) == Some(true)
    };
    let mut pages = sources.scripts.iter().filter(|it| is_markup(it));
    if let Some(page) = pages.find(is_plain).filter(|_| !module.is_module) {
        anyhow::bail!(
            "cannot move `{}`: {} loads {called} as a plain script, and that can have no `import` and \
             no `export`",
            item.name,
            display(root, page)
        );
    }
    let is_global = !module.is_module && !module.declared.is_empty();
    ensure!(
        !(is_global && path.ends_with(".d.ts")),
        "cannot move `{}`: what {called} declares is known in every file, and an `export` in it would \
         end that",
        item.name
    );
    Ok(())
}
