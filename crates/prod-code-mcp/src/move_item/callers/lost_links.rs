/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Links in documentation that lead to something private. Nobody opens that for a link, and it no longer
//! leads there from another module.

use super::doc_links::{Spelled, links};
use super::doc_text::pages;
use super::{Callers, Followed, Texts};
use crate::move_item::item::display;
use crate::move_item::world::{Place, World, module_at};
use std::collections::BTreeSet;
use std::ops::Range;

impl Callers<'_> {
    /// Tells of the links that led somewhere before the move and do not do so after it. `item` is the
    /// text of the one that has moved alone.
    pub fn lost_links(&self, item: &str, texts: &Texts, done: &mut Followed) {
        let after = self.after(texts);
        let mut seen = BTreeSet::new();
        for owner in after.nodes().filter(|it| it.scope.start == 0) {
            let text = self.text(texts, &owner.file);
            let is_near = texts.contains_key(&owner.file) || text.contains(self.name);
            if !is_near || !text.contains('[') || !seen.insert(owner.file.clone()) {
                continue;
            }
            let (old, new) = (self.modules_before(owner), self.modules(&after, owner));
            let own = self.span_of(item, (&text, owner.file == self.to[0].file));
            let from = &self.from[0];
            let home = self.before.places(&from.identity, &from.module.segments);
            let home = home.iter().find(|it| it.file.owner.file == from.file);
            let mut lost = BTreeSet::new();
            for page in pages(&text, owner.edition) {
                let at = page.first().map_or(0, |it| it.start);
                let Some(is) = module_at(&new, at) else {
                    continue;
                };
                let was = match &own {
                    Some(own) if own.contains(&at) => home,
                    _ => old.get(is.index()),
                };
                let Some(was) = was else { continue };
                for link in links(&text, &page) {
                    let names = Spelled::new(&text[link.path.clone()]).names();
                    if self.is_lost_link((was, is), &after, &names) {
                        lost.insert(names.join("::"));
                    }
                }
            }
            let called = display(self.root, &owner.file);
            done.notes.extend(lost.into_iter().map(|it| {
                format!(
                    "{called}: a link in its documentation leads to `{it}`, which is private there"
                )
            }));
        }
    }

    /// The place of the item in its new file.
    fn span_of(&self, item: &str, (text, is_target): (&str, bool)) -> Option<Range<usize>> {
        let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let item = item.replace("\r\n", "\n").replace('\n', ending);
        let start = text.find(&item).filter(|_| is_target && !item.is_empty())?;
        Some(start..start + item.len())
    }

    fn is_lost_link(&self, (was, is): (&Place, &Place), after: &World, names: &[String]) -> bool {
        let leads = |world: &World, place: &Place, names: &[String]| {
            !world
                .follow_in_code(place, names, false, u8::MAX)
                .is_empty()
        };
        // `Shop::open` goes by `Shop`.
        let known = (1..=names.len()).rev().map(|count| &names[..count]);
        let known = known.filter(|it| it.len() == names.len() || it.len() > 1);
        let mut known = known.filter(|it| leads(&self.before, was, &self.path_before(it)));
        let whole = known.next();
        whole.is_some_and(|it| !leads(after, is, it))
    }

    /// The path before the move for one that a text has after it.
    fn path_before(&self, names: &[String]) -> Vec<String> {
        let of = |module: &[String]| {
            let path = ["crate".to_string()]
                .into_iter()
                .chain(module.iter().cloned());
            path.chain([self.name.to_string()]).collect::<Vec<_>>()
        };
        let (old, new) = (
            of(&self.from[0].module.segments),
            of(&self.to[0].module.segments),
        );
        match names.strip_prefix(new.as_slice()) {
            Some(rest) => [old.as_slice(), rest].concat(),
            None => names.to_vec(),
        }
    }
}
