/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The code that has a trait only for its functions, `text.shout()` or `u8::parse()`. No use of the
//! name tells that it is needed.

use super::imports::{Lack, add};
use super::occurrences::ByStar;
use super::{Callers, Followed, Texts, User};
use crate::move_item::needs::{Member, names};
use crate::move_item::rust_syntax::unwrapped;
use crate::move_item::world::{Place, TYPE, World};
use ra_ap_syntax::AstNode;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Where the functions and constants of a trait are used.
#[derive(Default)]
pub(in crate::move_item) struct Calls {
    /// Their names.
    pub members: BTreeSet<String>,
    /// The places that the analyzer lists, by the files as they are.
    pub places: BTreeMap<PathBuf, Vec<(u32, u32)>>,
}

/// A place that uses the trait before the move.
struct TraitUse {
    /// The number of its module in the file.
    module: usize,
    /// The star of a block that brings the trait.
    star: Option<ByStar>,
    /// The conditions of the code.
    conditions: Vec<String>,
    /// Which of the members in the file it is.
    member: Option<usize>,
}

impl Callers<'_> {
    /// Adds an import of the trait where its functions are called and nothing brings it any more, as a
    /// star did. The analyzer does not know the code for other builds, and there the names tell it.
    pub fn methods(&self, calls: &Calls, texts: &mut Texts, done: &mut Followed) {
        if calls.members.is_empty() {
            return;
        }
        let krate = &self.from[0].identity;
        let macros = self.before.macros_with(krate, |body| {
            let mut own = body.members.iter();
            own.any(|it| calls.members.contains(&it.name))
        });
        let files: BTreeSet<&PathBuf> = self.before.nodes().map(|it| &it.file).collect();
        for file in files {
            let Ok(owners) = self.graph.users(file, self.to) else {
                continue;
            };
            let listed = calls.places.get(file);
            let text = self.before.text(file).unwrap_or_default();
            let has_one = || {
                let mut names = calls.members.iter().chain(&macros);
                names.any(|it| text.contains(it.as_str()))
            };
            if listed.is_none() && !(text.contains("cfg") && has_one()) {
                continue;
            }
            let user = User {
                file: file.clone(),
                path: self.path_for(&owners),
                owners,
            };
            self.methods_of(&user, calls, texts, done);
        }
    }

    /// The same for one file.
    pub(super) fn methods_of(
        &self,
        user: &User,
        calls: &Calls,
        texts: &mut Texts,
        done: &mut Followed,
    ) {
        let mut seen = BTreeSet::new();
        while !calls.members.is_empty() {
            let lacking = self.lacks_trait(user, calls, texts).into_iter();
            let mut lacking = lacking.filter(|it| !seen.contains(&it.number()));
            let Some(lack) = lacking.next() else { break };
            seen.insert(lack.number());
            let after = self.after(texts);
            let path = user.path.as_ref();
            let Some(path) = path.filter(|it| self.is_open(&after, &lack.place, it)) else {
                done.problems.push(self.is_closed(user, &after));
                continue;
            };
            self.add_line(&user.file, path, (&lack, &after, Vec::new()), texts, done);
        }
    }

    /// The places of a file that have lost the trait.
    fn lacks_trait(&self, user: &User, calls: &Calls, texts: &Texts) -> Vec<Lack> {
        let owner = &user.owners[0];
        let after = self.after(texts);
        let (before, now) = (
            self.modules(&self.before, owner),
            self.modules(&after, owner),
        );
        let mut lacking = Vec::new();
        let tree = unwrapped(&self.text(texts, &user.file), owner.edition).tree;
        let text = names(tree.syntax(), &|_| false);
        for it in self.uses_of_trait(&user.file, &before, calls) {
            let TraitUse {
                module,
                star,
                conditions,
                member,
            } = it;
            let (Some(was), Some(is)) = (before.get(module), now.get(module)) else {
                continue;
            };
            // An import in its block has the trait there. The members keep their order.
            let member = member.and_then(|it| text.members.get(it));
            let is_in_block = member.is_some_and(|it| {
                let mut imports = it.imports.iter();
                imports.any(|(parts, is_global)| {
                    let found = after.follow(is, parts, *is_global, TYPE);
                    found.iter().any(|it| self.is().contains(&it.target.key()))
                })
            });
            let by_star = |star: &ByStar, world: &World, place: &Place, keys: &BTreeSet<String>| {
                let found = world.follow(place, &star.parts, star.is_global, TYPE);
                found.iter().any(|it| keys.contains(&it.target.key()))
            };
            let by_module = |world: &World, place: &Place, keys: &BTreeSet<String>| {
                let mut keys = keys.iter();
                keys.any(|it| world.has_trait(place, self.name, it))
            };
            let had = star.is_some() || by_module(&self.before, was, &self.was());
            let has = is_in_block
                || by_module(&after, is, &self.is())
                || star
                    .as_ref()
                    .is_some_and(|it| by_star(it, &after, is, &self.is()));
            if !had || has {
                continue;
            }
            // The place behind the star is another one when the file has changed.
            let star = star.and_then(|it| {
                let end = text.stars.get(it.number)?.end;
                Some(ByStar { end, ..it })
            });
            let lack = Lack {
                place: is.clone(),
                star,
                conditions,
            };
            add(&mut lacking, lack);
        }
        lacking
    }

    /// Where a file as it is before the move uses the trait.
    fn uses_of_trait(&self, file: &Path, modules: &[Place], calls: &Calls) -> Vec<TraitUse> {
        let Some(top) = modules.first() else {
            return Vec::new();
        };
        let text = &top.file.text;
        let listed = calls.places.get(file).into_iter().flatten();
        let listed = listed
            .filter_map(|(line, column)| crate::signature::offset_of(text, *line, *column))
            .collect::<BTreeSet<usize>>();
        let tree = unwrapped(text, top.file.edition).tree;
        let found = names(tree.syntax(), &|_| false);
        let module_of = |at: usize| {
            let around = top.file.scopes.iter().enumerate();
            let around = around.filter(|(_, it)| it.span.contains(&at));
            around.min_by_key(|(_, it)| it.span.len()).map(|(it, _)| it)
        };
        let is_example = top.file.owner.kind == super::examples::KIND;
        let is_for_some = |it: &Member, place: &Place| {
            let is_plain = it.around.conditions.is_empty() && place.conditions().is_empty();
            (is_example || !is_plain) && calls.members.contains(&it.name)
        };
        let mut uses = Vec::new();
        for (index, one) in found.members.iter().enumerate() {
            let Some(module) = module_of(one.at) else {
                continue;
            };
            let place = &modules[module];
            if !listed.contains(&one.at) && !is_for_some(one, place) {
                continue;
            }
            let star = self.trait_by_star(place, (&one.around, &found.stars));
            uses.push(TraitUse {
                module,
                star,
                conditions: one.around.conditions.clone(),
                member: Some(index),
            });
        }
        // What a macro does where the file calls it.
        for call in found.used.iter().filter(|it| it.is_called(&found)) {
            let Some(module) = module_of(call.places[0]) else {
                continue;
            };
            let written = self.before.written_by(&modules[module], call);
            let members = written.into_iter().flat_map(|it| it.members);
            for one in members.filter(|it| is_for_some(it, &modules[module])) {
                let star = self.trait_by_star(&modules[module], (&one.around, &found.stars));
                uses.push(TraitUse {
                    module,
                    star,
                    conditions: one.around.conditions,
                    member: None,
                });
            }
        }
        // One that nothing in the code explains, such as in what a macro makes.
        let known: BTreeSet<usize> = found.members.iter().map(|it| it.at).collect();
        for at in listed.difference(&known) {
            uses.extend(module_of(*at).map(|module| TraitUse {
                module,
                star: None,
                conditions: Vec::new(),
                member: None,
            }));
        }
        uses
    }
}
