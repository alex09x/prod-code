/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Takes the imports out that a move leaves without a use, or has brought for nothing. Those that only
//! some builds go on needing become imports for these.

mod fate;
mod told;

use super::check::Finding;
use super::execute::{Job, Written};
use super::needs::without;
use super::notes::tell;
use super::ownership::features::PlainBuild;
use super::rust_syntax::{Condition, condition_of};
use super::spare::{Import, Need, spare_in_blocks};
use super::world::{Place, TYPE, Target, Use, World, conditions, scopes};
use fate::{Fate, Word, fate};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use told::{compact, is_told};

type Texts = BTreeMap<PathBuf, String>;

/// What has come of a clean-up.
#[derive(Default)]
pub(super) struct Cleaned {
    /// Some imports have gone.
    pub is_any: bool,
    /// Only the compiler can tell whether all is right.
    pub is_open: bool,
}

/// An import in a file of the move.
struct Spare {
    module: Vec<String>,
    twin: usize,
    one: Use,
    word: Word,
}

pub(super) struct Cleaner<'c> {
    job: &'c Job<'c>,
    build: PlainBuild,
    /// The imports that stand in the tests now, each with its file and with the note on it.
    placed: Vec<(PathBuf, Vec<String>, String)>,
    /// Those that have gone, and that the tests can need all the same.
    doubtful: Vec<(PathBuf, Spare)>,
}

impl<'c> Cleaner<'c> {
    pub fn new(job: &'c Job<'c>) -> Self {
        Self {
            job,
            build: PlainBuild::of(&job.plan.from[0]),
            placed: Vec::new(),
            doubtful: Vec::new(),
        }
    }

    fn world(&self, texts: &Texts) -> World<'c> {
        World::new(&self.job.plan.graph, texts.clone(), &self.job.plan.added)
    }

    /// The files as they were before the move.
    fn before(&self) -> World<'c> {
        World::new(&self.job.plan.graph, Texts::new(), &[])
    }

    pub fn clean(&mut self, written: &mut Written, found: &[Finding]) -> Cleaned {
        let mut done = Cleaned::default();
        self.blocks(written, found, &mut done);
        let before = self.before();
        for (file, all) in self.spare(written, found, &before) {
            for (at, spare) in all.into_iter().rev() {
                self.settle(written, (&file, at), spare, &before, &mut done);
            }
        }
        done
    }

    /// The text of a file as the move leaves it.
    fn text(&self, written: &Written, file: &Path) -> String {
        let text = written.texts.get(file).cloned();
        text.unwrap_or_else(|| std::fs::read_to_string(file).unwrap_or_default())
    }

    /// The places in a file where the compiler has found an import without a use.
    fn told(&self, text: &str, file: &Path, found: &[Finding]) -> Vec<usize> {
        let own = found
            .iter()
            .filter(|it| it.file == file && it.code == "unused_imports");
        own.filter_map(|it| crate::signature::offset_of(text, it.line, it.column))
            .collect()
    }

    fn blocks(&self, written: &mut Written, found: &[Finding], done: &mut Cleaned) {
        let (job, before) = (self.job, self.before());
        let mut was = super::callers::keys(&job.plan.from, &job.name, false);
        was.extend(super::callers::keys(&job.plan.from, &job.name, true));
        let told = found.iter().filter(|it| it.code == "unused_imports");
        let files: BTreeSet<PathBuf> = told.map(|it| it.file.clone()).collect();
        let changed = written.texts.keys().cloned();
        let files: BTreeSet<PathBuf> = files.into_iter().chain(changed).collect();
        for file in files.iter().filter(|it| is_rust(it)) {
            let text = self.text(written, file);
            let told = self.told(&text, file, found);
            let after = self.world(&written.texts);
            let how = (job.name.as_str(), &was);
            let spare = spare_in_blocks((file, job.edition), (&before, &after), how, &told);
            for at in spare.into_iter().rev() {
                let text = self.text(written, file);
                if let Some((text, note)) = without(&text, at, job.edition) {
                    written.texts.insert(file.clone(), text);
                    tell(&mut written.notes, &job.called(file), &note);
                    done.is_any = true;
                }
            }
        }
    }

    /// The imports that can be spare, by their files and places.
    fn spare(
        &self,
        written: &Written,
        found: &[Finding],
        before: &World,
    ) -> BTreeMap<PathBuf, BTreeMap<usize, Spare>> {
        let mut spare: BTreeMap<PathBuf, BTreeMap<usize, Spare>> = BTreeMap::new();
        let graph = &self.job.plan.graph;
        let after = self.world(&written.texts);
        // The graph does not have a new file.
        let module = |file: &Path| {
            let mut nodes = after.nodes_of(file).filter(|it| it.scope.start == 0);
            nodes.next().map(|it| it.module.segments.clone())
        };
        for it in found.iter().filter(|it| it.code == "unused_imports") {
            let text = self.text(written, &it.file);
            let at = crate::signature::offset_of(&text, it.line, it.column).unwrap_or(0);
            let told = it.message.split('`').skip(1).step_by(2).map(compact);
            let told: Vec<String> = told.collect();
            let is_empty_star = it
                .message
                .starts_with("glob import doesn't reexport anything");
            let scopes = scopes(
                &text,
                &module(&it.file).unwrap_or_default(),
                self.job.edition,
            );
            for (index, scope) in scopes.iter().enumerate() {
                let same = scopes[..index].iter();
                let twin = same.filter(|it| it.module == scope.module).count();
                for one in scope.uses.iter().filter(|it| it.span.contains(&at)) {
                    let is_star = one.local.is_none();
                    if !is_told(&text, one, &told) && !(is_star && is_empty_star) {
                        continue;
                    }
                    let own = Spare {
                        module: scope.module.clone(),
                        twin,
                        one: one.clone(),
                        word: Word::Unused,
                    };
                    let file = spare.entry(it.file.clone()).or_default();
                    file.insert(one.leaf.start, own);
                }
            }
        }
        // The compiler does not see the imports for other builds. And in its own build others can still
        // have what the item went by, but not in each of those.
        for (file, text) in written.texts.iter().filter(|(it, _)| is_rust(it)) {
            let Some(top) = graph.of_file(file).find(|it| it.scope.start == 0) else {
                continue;
            };
            let was = before.text(file).unwrap_or_default();
            let places = after.top(top).map_or(Vec::new(), |it| it.siblings());
            for (index, place) in places.iter().enumerate() {
                let around = after.conditions_of(place);
                let same = places[..index].iter();
                let twin = same.filter(|it| it.module() == place.module()).count();
                for one in &place.scope().uses {
                    let own = conditions(&one.attributes).chain(&around);
                    let own = own.filter(|it| *it != "#[cfg(test)]").cloned();
                    let own = condition_of(&own.collect::<Vec<_>>());
                    let is_seen = self.build.meets(&own) == Some(true);
                    let is_new = !was.contains(&text[one.leaf.clone()]);
                    let is_left = written.went_by.contains(&one.parts.join("::"));
                    if (is_seen && !is_left) || is_new || one.visibility.is_some() {
                        continue;
                    }
                    if !self.is_on_the_way(written, (&after, place), one) {
                        continue;
                    }
                    let own = Spare {
                        module: place.module().to_vec(),
                        twin,
                        one: one.clone(),
                        word: if is_seen { Word::Used } else { Word::Unknown },
                    };
                    let file = spare.entry(file.clone()).or_default();
                    file.entry(one.leaf.start).or_insert(own);
                }
            }
        }
        spare
    }

    /// Whether the item went by the import, or can have been reached by it: it leads to the old module
    /// or to one above that. The others are as needed as they were.
    fn is_on_the_way(
        &self,
        written: &Written,
        (world, place): (&World, &Place),
        one: &Use,
    ) -> bool {
        let found = || world.follow(place, &one.parts, one.is_global, TYPE);
        let is_old = |it: &Place| {
            let mut old = self.job.plan.from.iter();
            old.any(|old| {
                it.krate() == old.identity && old.module.segments.starts_with(it.module())
            })
        };
        written.went_by.contains(&one.parts.join("::"))
            || found().iter().any(|it| match &it.target {
                Target::Module(it) => is_old(it),
                _ => false,
            })
    }

    /// Lets one import go, or be where it is still needed.
    fn settle(
        &mut self,
        written: &mut Written,
        (file, at): (&Path, usize),
        spare: Spare,
        before: &World,
        done: &mut Cleaned,
    ) {
        let (job, one) = (self.job, &spare.one);
        let is_told = spare.word == Word::Unused;
        let text = self.text(written, file);
        let Some((rest, note)) = without(&text, at, job.edition) else {
            return;
        };
        let mut texts = written.texts.clone();
        texts.insert(file.to_path_buf(), rest);
        let import = Import {
            file,
            module: &spare.module,
            twin: spare.twin,
            one,
        };
        let (with, without) = (self.world(&written.texts), self.world(&texts));
        let Some(rest) = import.relinked(&with, &without) else {
            return;
        };
        texts.insert(file.to_path_buf(), rest);
        let needs = import.needs(&with, &without, before);
        let was = import.needs_before(job.plan, before);
        let path = one.parts.join("::");
        let is_ours = match &was {
            None => true,
            Some(was) => {
                let is_carried = is_told && written.went_by.contains(&path);
                !was.is_empty() || is_carried || import.brought(job.plan, before, &job.name)
            }
        };
        if !is_ours || import.is_shown(&with, &without) {
            return;
        }
        let is_met = |it: &Condition| self.build.meets(it) == Some(true);
        let known = import.known(&with).unwrap_or_default();
        match fate((&needs, &known), was.as_deref(), spare.word, &is_met) {
            Fate::Stays => {}
            Fate::Goes { is_doubtful } => {
                written.texts = texts;
                tell(&mut written.notes, &job.called(file), &note);
                done.is_any = true;
                // What the compiler has not told is as good as the look at the sources.
                done.is_open |= !is_told;
                let is_it = |it: &(PathBuf, Vec<String>, String)| it.0 == file && it.1 == one.parts;
                if let Some(index) = self.placed.iter().position(is_it) {
                    let (_, _, note) = self.placed.remove(index);
                    written.notes.retain(|it| *it != note);
                }
                if is_doubtful {
                    done.is_open = true;
                    written.users.extend(needs.into_iter().map(|it| it.file));
                    self.doubtful.push((file.to_path_buf(), spare));
                }
            }
            Fate::Under(condition) => {
                let how = (&with, &texts);
                let Some((texts, note)) = import.under(&condition, how, job.edition) else {
                    return;
                };
                written.texts = texts;
                self.place(written, (file, one), note);
                done.is_any = true;
                done.is_open |= needs.iter().any(|it| it.is_call || it.is_guess);
                written.users.extend(needs.into_iter().map(|it| it.file));
            }
            Fate::ToTests => {
                let own: Vec<Need> = needs.iter().filter(|it| !it.is_guess).cloned().collect();
                let test = Condition::Atom("test".to_string());
                let moved = import.in_tests(job.plan, &own, (&with, &texts));
                let moved = moved.or_else(|| import.under(&test, (&with, &texts), job.edition));
                if let Some((texts, note)) = moved {
                    written.texts = texts;
                    self.place(written, (file, one), note);
                    done.is_open = true;
                    written.users.extend(needs.into_iter().map(|it| it.file));
                }
            }
        }
    }

    /// Writes down where an import stands now.
    fn place(&mut self, written: &mut Written, (file, one): (&Path, &Use), note: String) {
        let note = format!("{}: {note}", self.job.called(file));
        written.notes.push(note.clone());
        self.placed
            .push((file.to_path_buf(), one.parts.clone(), note));
    }

    /// Lets the tests have the imports again that have gone in doubt, when the compiler has `found`
    /// more errors than `before`. True when there were some.
    pub fn restored(
        &mut self,
        written: &mut Written,
        before: &[Finding],
        found: &[Finding],
    ) -> bool {
        let doubtful = std::mem::take(&mut self.doubtful);
        let is_new = |it: &&Finding| {
            let same = |one: &&Finding| {
                one.is_error
                    && one.file == it.file
                    && (&one.code, &one.message) == (&it.code, &it.message)
            };
            it.is_error && !before.iter().any(|one| same(&one))
        };
        if doubtful.is_empty() || !found.iter().any(|it| is_new(&it)) {
            return false;
        }
        for (file, spare) in &doubtful {
            let import = Import {
                file,
                module: &spare.module,
                twin: spare.twin,
                one: &spare.one,
            };
            let test = Condition::Atom("test".to_string());
            let texts = Texts::from([(file.clone(), self.text(written, file))]);
            // It is gone already, with all that stood around it.
            let gone = World::new(&self.job.plan.graph, Texts::new(), &[]);
            let how = (&gone, &texts);
            let import = Import {
                one: &Use {
                    is_alone: false,
                    ..spare.one.clone()
                },
                ..import
            };
            if let Some((texts, note)) = import.under(&test, how, self.job.edition) {
                written.texts.extend(texts);
                self.place(written, (file, &spare.one), note);
            }
        }
        true
    }
}

fn is_rust(file: &Path) -> bool {
    file.extension().is_some_and(|it| it == "rs")
}
