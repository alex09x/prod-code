/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! Which files load which, by numbers. A checkout can have many thousands of them.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use super::view::View;

#[derive(Default)]
pub(super) struct Graph {
    pub files: Vec<PathBuf>,
    ids: HashMap<PathBuf, usize>,
    /// The files that each one loads, in their order.
    pub loads: Vec<Vec<usize>>,
}

impl Graph {
    /// The graph of the files `starts` and of all that they load. A compiler can leave out imports of
    /// types, and only for the `exact` files it is asked whether it does.
    pub fn of<'s>(
        view: &View,
        starts: impl IntoIterator<Item = &'s PathBuf>,
        exact: &BTreeSet<PathBuf>,
    ) -> Self {
        let mut graph = Self::default();
        for start in starts {
            graph.add(start);
        }
        while graph.loads.len() < graph.files.len() {
            let new = graph.loads.len()..graph.files.len();
            let files = graph.files[new.clone()].iter();
            let (asked, others) = files
                .cloned()
                .partition::<Vec<_>, _>(|it| exact.contains(it));
            view.read_loads(&asked);
            view.read_links(&others);
            for id in new {
                let file = &graph.files[id];
                let links = if exact.contains(file) {
                    view.loads(file)
                } else {
                    view.links(file)
                };
                let links = links.iter().map(|it| graph.add(it)).collect();
                graph.loads.push(links);
            }
        }
        graph
    }

    fn add(&mut self, file: &Path) -> usize {
        if let Some(known) = self.ids.get(file) {
            return *known;
        }
        let id = self.files.len();
        self.files.push(file.to_path_buf());
        self.ids.insert(file.to_path_buf(), id);
        id
    }

    pub fn id(&self, file: &Path) -> Option<usize> {
        self.ids.get(file).copied()
    }

    /// `starts` and all that they load.
    pub fn below(&self, starts: impl IntoIterator<Item = usize>) -> Vec<bool> {
        reached(&self.loads, starts)
    }

    /// `starts` and all that load them.
    pub fn above(&self, starts: impl IntoIterator<Item = usize>) -> Vec<bool> {
        let mut users = vec![Vec::new(); self.files.len()];
        for (file, loads) in self.loads.iter().enumerate() {
            loads.iter().for_each(|it| users[*it].push(file));
        }
        reached(&users, starts)
    }

    /// Whether each file is loaded by one that it loads itself.
    pub fn in_circles(&self) -> Vec<bool> {
        let count = self.files.len();
        let mut found = vec![false; count];
        // The way of Tarjan: a file and the ones behind it on the stack are a circle when none of them
        // leads to one that stands before it.
        let (mut order, mut lowest) = (vec![usize::MAX; count], vec![usize::MAX; count]);
        let mut is_open = vec![false; count];
        let (mut stack, mut next) = (Vec::new(), 0);
        for start in 0..count {
            if order[start] != usize::MAX {
                continue;
            }
            let mut way = vec![(start, 0)];
            while let Some((file, index)) = way.last_mut() {
                let file = *file;
                if *index == 0 {
                    (order[file], lowest[file]) = (next, next);
                    next += 1;
                    stack.push(file);
                    is_open[file] = true;
                }
                if let Some(other) = self.loads[file].get(*index).copied() {
                    *index += 1;
                    found[file] |= other == file;
                    if order[other] == usize::MAX {
                        way.push((other, 0));
                    } else if is_open[other] {
                        lowest[file] = lowest[file].min(order[other]);
                    }
                    continue;
                }
                way.pop();
                if let Some((above, _)) = way.last() {
                    lowest[*above] = lowest[*above].min(lowest[file]);
                }
                if lowest[file] == order[file] {
                    let first = stack.iter().rposition(|it| *it == file).unwrap_or(0);
                    let circle = stack.split_off(first);
                    for it in &circle {
                        is_open[*it] = false;
                        found[*it] |= circle.len() > 1;
                    }
                }
            }
        }
        found
    }
}

fn reached(links: &[Vec<usize>], starts: impl IntoIterator<Item = usize>) -> Vec<bool> {
    let mut found = vec![false; links.len()];
    let mut next: Vec<usize> = starts.into_iter().collect();
    while let Some(one) = next.pop() {
        if !std::mem::replace(&mut found[one], true) {
            next.extend(links[one].iter().filter(|it| !found[**it]));
        }
    }
    found
}

/// The places in `found` that are true.
pub(super) fn ids_in(found: &[bool]) -> impl Iterator<Item = usize> {
    let all = found.iter().enumerate();
    all.filter(|(_, it)| **it).map(|(id, _)| id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(loads: &[&[usize]]) -> Graph {
        Graph {
            files: vec![PathBuf::new(); loads.len()],
            ids: HashMap::new(),
            loads: loads.iter().map(|it| it.to_vec()).collect(),
        }
    }

    #[test]
    fn files_that_lead_back_to_themselves_are_in_a_circle() {
        let circles = |loads: &[&[usize]]| ids_in(&graph(loads).in_circles()).collect::<Vec<_>>();
        assert_eq!(circles(&[&[1], &[2], &[]]), Vec::<usize>::new());
        assert_eq!(circles(&[&[1, 1], &[2], &[1, 3], &[]]), [1, 2]);
        assert_eq!(circles(&[&[0]]), [0]);
        // Two circles that have a way between them, and one in one another.
        assert_eq!(
            circles(&[&[1], &[0, 2], &[3], &[4], &[2, 5], &[]]),
            [0, 1, 2, 3, 4]
        );
        assert_eq!(circles(&[&[1, 3], &[2], &[1, 0], &[4], &[]]), [0, 1, 2]);
    }

    #[test]
    fn the_files_above_and_below_are_found() {
        let graph = graph(&[&[1], &[2, 3], &[], &[1], &[0]]);
        let below = |start: usize| ids_in(&graph.below([start])).collect::<Vec<_>>();
        let above = |start: usize| ids_in(&graph.above([start])).collect::<Vec<_>>();
        assert_eq!(below(3), [1, 2, 3]);
        assert_eq!(above(1), [0, 1, 3, 4]);
        assert_eq!(above(4), [4]);
    }
}
