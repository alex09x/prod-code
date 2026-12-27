/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! Files that load each other. One of them runs first, and what it needs of the others then has to
//! be there.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::graph::{Graph, ids_in};
use super::steps::{Call, Chance, Need};
use super::view::View;

/// What a file needs too early.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Failure {
    pub file: PathBuf,
    pub at: usize,
    pub name: String,
    /// The file that is to have it, which can be the same one.
    pub from: PathBuf,
    /// Whether the code runs so early, which another function can decide.
    pub chance: Chance,
}

/// What fails after a change and did not before, each with the file that is loaded first then. The
/// change is in the `changed` files.
pub(super) fn new_failures(
    before: &View,
    after: &View,
    changed: &BTreeSet<PathBuf>,
) -> Vec<(PathBuf, Failure)> {
    // Only for files in a circle it matters who loads them.
    let near = Graph::of(after, changed, changed);
    let is_alone = !near.in_circles().contains(&true);
    let program = |view| {
        let scripts = &after.files.scripts;
        let graph = Graph::of(view, if is_alone { changed } else { scripts }, changed);
        Program::new(view, graph, changed)
    };
    let (is, was) = (program(after), std::cell::OnceCell::new());
    let mut found: Vec<(PathBuf, Failure)> = Vec::new();
    for start in is.starts(after, changed) {
        let Some(failure) = is.failure(start) else {
            continue;
        };
        let is_told = found
            .iter()
            .any(|(_, it)| (&it.file, &it.name) == (&failure.file, &failure.name));
        if is_told {
            continue;
        }
        let was = was.get_or_init(|| program(before));
        let start = is.graph.files[start].clone();
        let old = was.graph.id(&start).and_then(|it| was.failure(it));
        if old.is_none_or(|it| failure.chance > it.chance) {
            found.push((start, failure));
        }
    }
    found
}

/// A name that the code of a file needs of itself or of another file that matters.
struct Want {
    /// The file that has it, and the name there.
    file: usize,
    name: usize,
    /// The number of `Shop.make` of `Shop.make()`.
    body: usize,
    at: usize,
    call: Call,
    chance: Chance,
}

/// What a file does while it loads, as far as it matters.
#[derive(Default)]
struct Part {
    /// What each statement needs, and the names that have a value behind it.
    steps: Vec<(Vec<Want>, Vec<usize>)>,
    bodies: HashMap<usize, Vec<Want>>,
    /// The names that have a value before the code of the file runs.
    ready: HashSet<usize>,
}

/// The names of the files, by numbers.
#[derive(Default)]
struct Names {
    ids: HashMap<(usize, String), usize>,
    all: Vec<String>,
}

impl Names {
    fn id(&mut self, file: usize, name: &str) -> usize {
        let new = self.all.len();
        let id = *self.ids.entry((file, name.to_string())).or_insert(new);
        if id == new {
            self.all.push(name.to_string());
        }
        id
    }
}

/// The files of a checkout that can fail to load.
struct Program {
    graph: Graph,
    names: Names,
    /// The files in a circle that the change can reach.
    members: Vec<bool>,
    /// They, all that lead to them, and all that they lead to: only of these it matters when they run.
    matters: Vec<bool>,
    parts: HashMap<usize, Part>,
    /// What came out for the files that ran in this order.
    known: RefCell<HashMap<Vec<usize>, Option<Failure>>>,
}

impl Program {
    fn new(view: &View, mut graph: Graph, changed: &BTreeSet<PathBuf>) -> Self {
        let changed: Vec<usize> = changed.iter().filter_map(|it| graph.id(it)).collect();
        let near = graph.below(changed.iter().copied());
        let circles = graph.in_circles();
        let members: Vec<bool> = near.iter().zip(&circles).map(|(a, b)| *a && *b).collect();
        let above = graph.above(ids_in(&members));
        let below = graph.below(ids_in(&members));
        let matters: Vec<bool> = above.iter().zip(&below).map(|(a, b)| *a || *b).collect();
        // A compiler leaves out the imports of types. In the others a circle can only become smaller.
        let files: Vec<PathBuf> = ids_in(&matters).map(|it| graph.files[it].clone()).collect();
        view.read_loads(&files);
        for id in ids_in(&matters) {
            let loads = view.loads(&graph.files[id]);
            graph.loads[id] = loads.iter().filter_map(|it| graph.id(it)).collect();
        }
        let mut program = Self {
            graph,
            names: Names::default(),
            members,
            matters,
            parts: HashMap::new(),
            known: RefCell::default(),
        };
        program.read_parts(view, &below, &changed);
        program
    }

    fn read_parts(&mut self, view: &View, below: &[bool], changed: &[usize]) {
        let run: BTreeSet<usize> = ids_in(&self.members)
            .chain(changed.iter().copied())
            .collect();
        let mut next: Vec<usize> = run.iter().copied().collect();
        while !next.is_empty() {
            next.retain(|it| !self.parts.contains_key(it));
            let files: Vec<PathBuf> = next
                .iter()
                .map(|it| self.graph.files[*it].clone())
                .collect();
            view.read_modules(&files);
            for id in std::mem::take(&mut next) {
                if self.parts.contains_key(&id) {
                    continue;
                }
                // Another file has run before.
                let is_asked = |it: usize| it == id || below[it];
                // One that is in no circle has all that it needs, but its functions can be called
                // before it runs.
                let part = self.part(view, id, run.contains(&id), &is_asked);
                let steps = part.steps.iter().flat_map(|(wants, _)| wants);
                let all = steps.chain(part.bodies.values().flatten());
                next.extend(all.map(|it| it.file));
                self.parts.insert(id, part);
            }
        }
    }

    fn part(
        &mut self,
        view: &View,
        id: usize,
        is_run: bool,
        is_asked: &dyn Fn(usize) -> bool,
    ) -> Part {
        let file = self.graph.files[id].clone();
        let module = view.module(&file);
        let Ok(module) = module.as_ref() else {
            return Part::default();
        };
        let wants = |needs: &[Need], names: &mut Names| {
            let wants = needs.iter().filter_map(|need| {
                let (other, name, part) = found(view, &file, need)?;
                let other = self.graph.id(&other).filter(|it| is_asked(*it))?;
                Some(Want {
                    file: other,
                    name: names.id(other, &name),
                    body: names.id(other, &format!("{name}{part}")),
                    at: need.at,
                    call: need.call,
                    chance: need.chance,
                })
            });
            wants.collect::<Vec<_>>()
        };
        let names = &mut self.names;
        let mut part = Part::default();
        for step in module.steps.iter().filter(|_| is_run) {
            let needs = wants(&step.needs, names);
            let binds = step.binds.iter().map(|it| names.id(id, it)).collect();
            part.steps.push((needs, binds));
        }
        for (name, needs) in &module.bodies {
            let needs = wants(needs, names);
            part.bodies.insert(names.id(id, name), needs);
        }
        part.ready = module.ready.iter().map(|it| names.id(id, it)).collect();
        part
    }

    /// The files that can be loaded first: those that no other one loads, those that a `package.json`
    /// names, and in a circle that none of these leads to each one. The `changed` ones outside of a
    /// circle are asked themselves.
    fn starts(&self, view: &View, changed: &BTreeSet<PathBuf>) -> Vec<usize> {
        let graph = &self.graph;
        let above = graph.above(ids_in(&self.members));
        let mut is_loaded = vec![false; graph.files.len()];
        for file in ids_in(&above) {
            graph.loads[file]
                .iter()
                .for_each(|it| is_loaded[*it] = true);
        }
        let packages = &view.files.packages;
        let is_named = |it: usize| packages.names_file(&graph.files[it]);
        let first = ids_in(&above).filter(|it| !is_loaded[*it] || is_named(*it));
        let mut starts: BTreeSet<usize> = first.collect();
        let reached = graph.below(starts.iter().copied());
        starts.extend(ids_in(&self.members).filter(|it| !reached[*it]));
        let changed = changed.iter().filter_map(|it| graph.id(it));
        starts.extend(changed.filter(|it| !self.members[*it]));
        starts.into_iter().collect()
    }

    /// What goes wrong when `start` is loaded first.
    fn failure(&self, start: usize) -> Option<Failure> {
        let mut is_started = vec![false; self.graph.files.len()];
        is_started[start] = true;
        let mut order = Vec::new();
        let mut way = vec![(start, 0)];
        while let Some((file, index)) = way.last_mut() {
            if let Some(next) = self.graph.loads[*file].get(*index).copied() {
                *index += 1;
                if self.matters[next] && !std::mem::replace(&mut is_started[next], true) {
                    way.push((next, 0));
                }
                continue;
            }
            if self.parts.contains_key(file) {
                order.push(*file);
            }
            way.pop();
        }
        if let Some(known) = self.known.borrow().get(&order) {
            return known.clone();
        }
        let failure = self.run(&order);
        let mut known = self.known.borrow_mut();
        known.insert(order, failure.clone());
        failure
    }

    /// What goes wrong when the files run in this `order`.
    fn run(&self, order: &[usize]) -> Option<Failure> {
        let mut run = Run {
            program: self,
            done: HashSet::new(),
            bound: HashSet::new(),
            maybe: None,
        };
        for file in order {
            if let Err(failure) = run.file(*file) {
                return Some(failure);
            }
        }
        run.maybe
    }
}

/// The file that has what `need` of `file` names, its name there, and the part of it: `.make`.
fn found(view: &View, file: &Path, need: &Need) -> Option<(PathBuf, String, String)> {
    let (other, name) = view.origin(file, &need.name)?;
    let mut part = need.part.clone();
    let (other, name) = match name.as_str() {
        // `a.take` of `import * as a`.
        "*" => view.origin_of_shown(Path::new(&other), &part.take()?),
        _ => (other, name),
    };
    let other = PathBuf::from(other);
    let module = view.module(&other);
    let module = module.as_ref().as_ref().ok()?;
    let mut steps = module.steps.iter();
    // What comes from a package by a star is known by nobody here.
    let is_known = module.ready.contains(&name) || steps.any(|it| it.binds.contains(&name));
    let part = part.map_or(String::new(), |it| format!(".{it}"));
    is_known.then_some((other, name, part))
}

struct Run<'p> {
    program: &'p Program,
    done: HashSet<usize>,
    /// The names that have a value in the files that are not done.
    bound: HashSet<usize>,
    maybe: Option<Failure>,
}

impl Run<'_> {
    fn file(&mut self, file: usize) -> Result<(), Failure> {
        let program = self.program;
        for (wants, binds) in program.parts.get(&file).iter().flat_map(|it| &it.steps) {
            for want in wants {
                self.want(file, want, Chance::Sure, &mut HashSet::new())?;
            }
            self.bound.extend(binds);
        }
        self.done.insert(file);
        Ok(())
    }

    /// Whether `want` of `file` is there, and what a call of it needs.
    fn want(
        &mut self,
        file: usize,
        want: &Want,
        chance: Chance,
        seen: &mut HashSet<usize>,
    ) -> Result<(), Failure> {
        let program = self.program;
        let chance = chance.min(want.chance);
        let Some(part) = program.parts.get(&want.file) else {
            return Ok(());
        };
        let is_there = self.done.contains(&want.file)
            || part.ready.contains(&want.name)
            || self.bound.contains(&want.name);
        if !is_there {
            let failure = Failure {
                file: program.graph.files[file].clone(),
                at: want.at,
                name: program.names.all[want.name].clone(),
                from: program.graph.files[want.file].clone(),
                chance,
            };
            if chance == Chance::Sure {
                return Err(failure);
            }
            if self.maybe.as_ref().is_none_or(|it| it.chance < chance) {
                self.maybe = Some(failure);
            }
            return Ok(());
        }
        let inside = part.bodies.get(&want.body);
        let inside = inside.filter(|_| want.call != Call::No);
        if let Some(inside) = inside
            && seen.insert(want.body)
        {
            let chance = match want.call {
                Call::Maybe(called) => chance.min(called),
                _ => chance,
            };
            for inner in inside {
                self.want(want.file, inner, chance, seen)?;
            }
        }
        Ok(())
    }
}
