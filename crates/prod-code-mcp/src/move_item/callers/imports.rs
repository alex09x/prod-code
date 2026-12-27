/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The import that a file gets when it no longer has the item.

use super::occurrences::{ByStar, by_star};
use super::{Callers, Followed, Texts, User};
use crate::move_item::item::display;
use crate::move_item::needs::{Around, Line, Star, with_line_behind, with_lines_in};
use crate::move_item::rust_syntax::{
    Condition, condition_of, is_known, is_never, opposite, without_implied,
};
use crate::move_item::world::{By, Place, World, conditions};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// A module in its file, and a star there.
pub(super) type Number = (usize, Option<usize>);

/// Code that uses the item by its name alone and no longer has it.
pub(super) struct Lack {
    pub place: Place,
    /// The star in a block that brought it.
    pub star: Option<ByStar>,
    /// The conditions that all of that code has.
    pub conditions: Vec<String>,
}

impl Lack {
    pub fn number(&self) -> Number {
        let star = self.star.as_ref().map(|it| it.number);
        (self.place.index(), star)
    }
}

/// Adds the code of `lack` to what is known of that place.
pub(super) fn add(all: &mut Vec<Lack>, lack: Lack) {
    match all.iter_mut().find(|it| it.number() == lack.number()) {
        Some(known) => known.conditions = either(&known.conditions, &lack.conditions),
        None => all.push(lack),
    }
}

/// The conditions of what is there under those of the one or of the other.
fn either(one: &[String], other: &[String]) -> Vec<String> {
    let common = one.iter().filter(|it| other.contains(it));
    let common: Vec<String> = common.cloned().collect();
    let rest = |all: &[String]| {
        let own = all.iter().filter(|it| !common.contains(it));
        condition_of(&own.cloned().collect::<Vec<_>>())
    };
    match rest(one).or(&rest(other)) {
        Condition::True => common,
        any => {
            let any = format!("#[cfg({any})]");
            [common.as_slice(), &[any]].concat()
        }
    }
}

impl Callers<'_> {
    /// The places in a file that use the name alone and do not have the item. An inner module does not
    /// see the names of the outer one.
    pub(super) fn lacks(&self, user: &User, texts: &Texts, is_bare: bool) -> Vec<Lack> {
        let owner = &user.owners[0];
        let modules = self.modules(&self.before, owner);
        let found = self.occurrences(&modules, &self.text(texts, &user.file));
        let after = self.after(texts);
        let places = self.modules(&after, owner);
        let has_it = |place: &Place, star: Option<&ByStar>, kinds: u8, known: &[String]| {
            let mut there = after.lookup(place, self.name, kinds);
            if let Some(it) = star {
                let own = after
                    .follow(place, &it.parts, it.is_global, kinds)
                    .into_iter();
                there.extend(own.map(|mut one| {
                    one.conditions.extend(it.own.iter().cloned());
                    one
                }));
            }
            self.is_there(&after, place, &self.mine(&there), known)
        };
        let mut lacking = Vec::new();
        if let Some(first) = places.first().filter(|_| is_bare)
            && !has_it(first, None, u8::MAX, &[])
        {
            lacking.push(Lack {
                place: first.clone(),
                star: None,
                conditions: Vec::new(),
            });
        }
        for it in found.iter().filter(|it| it.is_bare()) {
            let Some(place) = places.get(it.scope) else {
                continue;
            };
            for way in self.ways(it) {
                if !has_it(place, it.star.as_ref(), it.kinds, way) {
                    let lack = Lack {
                        place: place.clone(),
                        star: it.star.clone(),
                        conditions: way.clone(),
                    };
                    add(&mut lacking, lack);
                }
            }
        }
        lacking
    }

    /// Adds the import to the places in a file that use the name alone and no longer have it.
    pub(super) fn import(
        &self,
        (user, is_bare): (&User, bool),
        texts: &mut Texts,
        seen: &mut BTreeSet<(PathBuf, Number)>,
        done: &mut Followed,
    ) {
        // One that `use super::*` brings to an inner module comes with that of the outer one.
        loop {
            let lacking = self.lacks(user, texts, is_bare).into_iter();
            let key = |it: &Lack| (user.file.clone(), it.number());
            let mut lacking = lacking.filter(|it| !seen.contains(&key(it)));
            let Some(lack) = lacking.next() else {
                break;
            };
            seen.insert(key(&lack));
            let after = self.after(texts);
            let path = user.path.as_ref();
            let Some(path) = path.filter(|it| self.is_open(&after, &lack.place, it)) else {
                done.problems.push(self.is_closed(user, &after));
                continue;
            };
            let others = self.beside(&after, &lack.place);
            self.add_line(&user.file, path, (&lack, &after, others), texts, done);
        }
    }

    /// The builds in which the module at `place` has nothing by the name but what a star brings. An import
    /// of the item for some builds stays, and so does `#[cfg(test)] use mock::take;`.
    fn beside(&self, after: &World, place: &Place) -> Vec<String> {
        let there = after.lookup(place, self.name, self.shape.kinds);
        let there = there.iter().filter(|it| !is_never(&it.conditions));
        let own = there.filter_map(|it| match it.by {
            By::Import(index) => Some(&place.scope().uses[index].attributes),
            By::Own => Some(&it.target.item()?.attributes),
            _ => None,
        });
        let own = own.map(|it| conditions(it).cloned().collect::<Vec<_>>());
        own.filter_map(|it| opposite(&it)).collect()
    }

    /// Writes the import of `path` for a place in the file, under what is known of the code there and
    /// under the `others`.
    pub(super) fn add_line(
        &self,
        file: &Path,
        path: &str,
        (lack, after, others): (&Lack, &World, Vec<String>),
        texts: &mut Texts,
        done: &mut Followed,
    ) {
        let place = &lack.place;
        let mut here = after.conditions_of(place);
        here.extend(lack.star.iter().flat_map(|it| it.conditions.clone()));
        let own = self.conditions.iter().chain(&lack.conditions);
        let own = own.filter(|it| !here.contains(it) && is_known(it)).cloned();
        let mut conditions: Vec<String> = Vec::new();
        for it in own.chain(others) {
            if !conditions.contains(&it) {
                conditions.push(it);
            }
        }
        let line = Line {
            conditions: without_implied(conditions, &here),
            text: format!("use {path};"),
        };
        let note = format!("{}: added `{}`", display(self.root, file), line.text);
        let text = self.text(texts, file);
        let text = match &lack.star {
            Some(star) => with_line_behind(&text, star.end, &line),
            None => with_lines_in(&text, place.scope().span.start, &[line], place.file.edition),
        };
        texts.insert(file.to_path_buf(), text);
        done.notes.push(note);
    }

    /// The star in a block that brings the trait to a call there before the move, and whether it does
    /// so after it.
    pub(super) fn trait_by_star(
        &self,
        place: &Place,
        (around, stars): (&Around, &[Star]),
    ) -> Option<ByStar> {
        let was = self.was();
        let kinds = crate::move_item::world::TYPE;
        let all = by_star(&self.before, place, (around, stars), (self.name, kinds));
        let mut all = all.into_iter().filter(|(_, found)| {
            let mut found = found.iter();
            found.any(|it| was.contains(&it.target.key()))
        });
        Some(all.next()?.0)
    }
}
