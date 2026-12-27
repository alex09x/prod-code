/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! What a move of a declaration in Python writes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use super::files::{Files, module_path};
use super::follow::Route;
use super::item::{self, Item};
use super::linked::Change;
use super::loading::loaded_by;
use super::module::Module;
use super::read::read;
use super::rewrite::Planner;
use super::sources::{Sources, sources};
use super::ties::{filled_at, knows, losing, needed_by_name, noted_above, registers};
use super::view::View;
use crate::move_polyglot::edits::{marked, text_in};
use crate::move_polyglot::finish::Plan;
use crate::move_polyglot::specifiers::display;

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
    let module = read(&text, Module::of);
    let item = read(&text, |source| item::at(source, &module, at, &from))?;
    let new_module = read(new_text.as_deref().unwrap_or_default(), Module::of);
    for (called, module) in [(&from, &module), (&to, &new_module)] {
        ensure!(!module.has_errors, "cannot read {called} as code");
    }

    let Sources {
        mut scripts,
        settings,
    } = sources(root);
    if new_text.is_none() {
        scripts.push(new.to_path_buf());
    }
    let files = Files::new(root, scripts.iter().cloned());
    let before = View::new(&files, BTreeMap::new());
    let plugins = plugins(&files, &scripts, &text[item.lines.clone()]);
    let tie = read(&text, |source| {
        needed_by_name(source, (old, new), &item, &plugins)
    });
    let mut uses = module.uses.iter();
    let route = Route {
        item: &item,
        old,
        new,
        files: &files,
        is_kept: tie.is_some()
            || uses.any(|it| it.name == item.name && !item.lines.contains(&it.span.start)),
        follows: only_needed(&module, &item),
    };
    let mut planner = Planner {
        root,
        route: &route,
        before: &before,
        text: &text,
        module: &module,
        scripts: &scripts,
        with_stars: Vec::new(),
        with_code: Vec::new(),
        has_subclasses: text.contains("__subclasses__()"),
        has_quotes: false,
        notes: Vec::new(),
        problems: Vec::new(),
    };
    let mut texts = BTreeMap::new();
    let around = planner.around(&scripts, &mut texts);
    let arrived = planner.new_file(new_text.as_deref(), &around)?;
    texts.insert(new.to_path_buf(), arrived);
    let mut left = planner.old_file(&around, false, false);
    if route.is_kept && tie.is_none() && planner.is_only_typed() {
        let mut texts = texts.clone();
        texts.insert(old.to_path_buf(), left.clone());
        // Only the type checker needs it then, and neither file has to wait for the other.
        if planner.stops(old, &texts) {
            left = planner.old_file(&around, true, false);
        }
    }
    texts.insert(old.to_path_buf(), left);
    planner.stars(&mut texts);
    planner.leave_filled(&around, &mut texts);
    planner.keep_registered(&around, &mut texts);
    planner.tell_split(&around);
    planner.patches(&around);
    planner.in_two_parts(&around);
    planner.by_module(&around);
    planner.in_texts();
    planner.read_types(&around);
    planner.in_settings(&settings);

    let after = View::new(&files, texts.clone());
    let change = Change {
        before: &before,
        after: &after,
        route: &route,
        root,
    };
    let mut asked: BTreeSet<PathBuf> = around.iter().cloned().collect();
    asked.extend(texts.keys().cloned());
    let problems = change.problems(&asked);
    planner.covered(&after);
    planner.lost_by_package(&after);
    planner.started(&after, &texts);
    let known = planner.known(&after, &texts);
    let (mut notes, mut all) = (planner.notes, planner.problems);
    all.extend(problems);
    notes.extend(change.acting(&asked));
    let is_circle = |view: &View| {
        let takes = |file: &Path, from: &Path| {
            let module = view.module(file);
            let mut written = module.imports.iter().map(|it| &it.written);
            written.any(|it| files.file(file, it).as_deref() == Some(from))
        };
        takes(old, new) && takes(new, old)
    };
    if is_circle(&after) && !is_circle(&before) {
        notes.push(format!("{from} and {to} import each other now"));
    }
    let mut seen = BTreeSet::new();
    notes.retain(|it| seen.insert(it.clone()));
    let untouched = around.into_iter().filter(|it| !texts.contains_key(it));
    Ok(Plan {
        member_of: None,
        moved_lines: text[item.lines.clone()].lines().count(),
        name: item.name.clone(),
        notes,
        problems: all,
        untouched: untouched.collect(),
        known,
        texts: marked_all(texts),
    })
}

/// The names that the item has from imports of the module, and nothing else there uses.
fn only_needed(module: &Module, item: &Item) -> BTreeSet<String> {
    let names = item.needs.keys().filter(|name| {
        let mut uses = module.uses.iter();
        let is_used = uses.any(|it| it.name == **name && !item.lines.contains(&it.span.start));
        !is_used && !module.own.contains_key(*name) && !module.import_of(name).is_empty()
    });
    names.cloned().collect()
}

fn marked_all(texts: BTreeMap<PathBuf, String>) -> BTreeMap<PathBuf, String> {
    let texts = texts.into_iter();
    let texts = texts.map(|(file, text)| {
        let text = marked(&file, text);
        (file, text)
    });
    texts.collect()
}

/// The files that `pytest_plugins = ["tests.fixtures.db"]` names, when the item is a fixture or a hook.
fn plugins(files: &Files, scripts: &[PathBuf], item: &str) -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();
    if !["fixture", "def pytest_"]
        .iter()
        .any(|it| item.contains(it))
    {
        return found;
    }
    for file in scripts {
        let text = text_in(file).unwrap_or_default();
        let named = text.split_once("pytest_plugins").map(|(_, it)| it);
        let named = named.and_then(|it| it.split_once('=')).map(|(_, it)| it);
        let list = named.map_or("", |it| match it.trim_start().starts_with(['[', '(']) {
            true => it.split([']', ')']).next().unwrap_or_default(),
            false => it.lines().next().unwrap_or_default(),
        });
        let names = list.split(['"', '\'']).skip(1).step_by(2);
        found.extend(names.filter_map(|it| files.file(file, it)));
    }
    found
}

impl Planner<'_> {
    /// The old module and the ones that it loads, when they fill the item, each with the place where:
    /// `from . import views` below `app = App()`, and the routes stand there.
    fn fillers(&self, around: &[PathBuf]) -> Vec<(PathBuf, usize)> {
        let (item, old) = (self.route.item, self.route.old);
        let named = std::slice::from_ref(&item.name);
        let is_known = self.has_subclasses || knows(self.before, old, named, 0);
        let own = read(self.text, |source| {
            let named = (item.name.as_str(), &item.lines);
            filled_at(source, self.module, named, is_known)
        });
        let mut found: Vec<_> = own.map(|at| (old.to_path_buf(), at)).into_iter().collect();
        let below = loaded_by(self.before, old);
        for file in around.iter().filter(|it| below.contains(*it)) {
            let module = self.before.module(file);
            let is_old = |it: &str| self.route.files.file(file, it).as_deref() == Some(old);
            let imports = module.imports.iter().filter(|it| it.module.is_some());
            let mut entries = imports
                .filter(|it| is_old(&it.written))
                .flat_map(|it| &it.entries);
            let Some(entry) = entries.find(|it| it.name == item.name) else {
                continue;
            };
            let at = read(&self.before.text(file), |source| {
                filled_at(source, &module, (&entry.local, &(0..0)), is_known)
            });
            found.extend(at.map(|at| (file.clone(), at)));
        }
        found
    }

    /// Leaves the imports of the item as they are in the files that would no longer load what fills it:
    /// `app` without its routes is of no use to them.
    fn leave_filled(&mut self, around: &[PathBuf], texts: &mut BTreeMap<PathBuf, String>) {
        let (item, old) = (self.route.item, self.route.old);
        for (filler, at) in self.fillers(around) {
            let after = View::new(self.route.files, texts.clone());
            let files: BTreeSet<PathBuf> = texts.keys().cloned().collect();
            let lost = losing(&files, (self.before, &filler), (&after, &filler));
            let place = self.place_in(&filler, &self.before.text(&filler), at);
            if !lost.is_empty() && !self.route.is_kept {
                let mut with_line = texts.clone();
                with_line.insert(old.to_path_buf(), self.old_file(around, false, true));
                if self.stops(old, &with_line) {
                    self.problems.push(format!(
                        "{} would no longer load {}, which does more with `{}` ({place} before the move)",
                        self.called(&lost[0]),
                        self.called(&filler),
                        item.name
                    ));
                    continue;
                }
                *texts = with_line;
            }
            let from = self.called(old);
            let what = match filler == old {
                true => "does more with it".to_string(),
                false => format!("loads {}, and that does more with it", self.called(&filler)),
            };
            for file in lost {
                texts.remove(&file);
                let called = self.called(&file);
                self.notes
                    .retain(|it| !it.starts_with(&format!("{called}: ")));
                self.notes.push(format!(
                    "{called} goes on having `{}` from {from}, which {what} ({place} before the move)",
                    item.name
                ));
            }
        }
    }

    /// Lets the old module import an item that nobody else would load: a route, a command, a table.
    fn keep_registered(&mut self, around: &[PathBuf], texts: &mut BTreeMap<PathBuf, String>) {
        let (item, old, new): (&Item, _, _) = (self.route.item, self.route.old, self.route.new);
        let of = (self.before, old);
        let above = read(self.text, |source| {
            let is_known = registers(of, source, item, self.has_subclasses);
            is_known.then(|| noted_above(of, source, item))
        });
        let Some(above) = above else { return };
        // Of two routes that fit the first one wins.
        let order = above.map(|(by, other)| {
            let (name, old, new) = (&item.name, self.called(old), self.called(new));
            format!("`{by}` gets `{name}` before `{other}` now, as {old} loads {new} first")
        });
        let after = View::new(self.route.files, texts.clone());
        let files: BTreeSet<PathBuf> = around.iter().chain(texts.keys()).cloned().collect();
        let users = losing(&files, (self.before, old), (&after, new));
        // `def ready(): from . import receivers`
        let has = |view: &View, file: &Path, other: &Path| {
            let module = view.module(file);
            let mut imports = module.imports.iter();
            imports.any(|import| {
                let mut entries = import.entries.iter();
                let is_it = |it: PathBuf| it == module_path(other);
                view.files.file(file, &import.written).as_deref() == Some(other)
                    || entries.any(|it| view.module_of(file, import, it).is_some_and(is_it))
            })
        };
        let is_alone = !files.iter().any(|it| it != old && it != new);
        let is_loaded = loaded_by(&after, old).contains(new);
        let is_late = around
            .iter()
            .any(|it| has(self.before, it, old) && !has(&after, it, new));
        if is_loaded {
            // The package that loads one after the other keeps the order.
            return self.notes.extend(order.filter(|_| has(&after, old, new)));
        }
        if users.is_empty() && !is_alone && !is_late {
            return;
        }
        let mut with_line = texts.clone();
        let notes = self.notes.clone();
        with_line.insert(old.to_path_buf(), self.old_file(around, false, true));
        if self.stops(old, &with_line) {
            self.notes = notes;
            self.problems.push(format!(
                "nothing loads {} for `{}`, which something else has to get to know",
                self.called(new),
                item.name
            ));
            return;
        }
        *texts = with_line;
        self.notes.extend(order);
    }

    /// Says so when others give the item a value by the old module, and that has a copy of it now.
    fn tell_split(&mut self, around: &[PathBuf]) {
        let name = &self.route.item.name;
        if !self.route.is_kept {
            return;
        }
        if let Some(place) = self.assigned_by_others(name, around) {
            self.problems.push(format!(
                "`{name}` gets another value from outside, and {} would not see it any more ({place})",
                self.called(self.route.old)
            ));
        }
    }
}
