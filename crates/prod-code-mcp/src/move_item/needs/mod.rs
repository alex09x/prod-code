/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What an item needs of its old module, and how the new one gets it.

mod attributes;
mod blocks;
mod code;
mod cuts;
mod files;
mod known;
mod links;
mod merged;
mod names;
mod paths;
mod spelled;
mod std_traits;
mod text;
mod tokens;
mod traits;
mod types;
mod unknown;
mod walk;
mod ways;

use super::callers::stars::by_block;
use super::rust_syntax::{is_known as is_plain, is_never, range, without_implied};
use super::world::{
    By, Found, Named, Place, Target, VALUE, World, attributes, conditions, is_test,
};
pub(crate) use cuts::without_braces;
pub(super) use cuts::{import_at, without};
pub(super) use files::included;
pub(super) use known::is_in_all as is_in_all_modules;
use known::is_of_language;
pub(super) use links::{by_path, keys, linked, path_for, relinked};
use merged::merged;
pub(super) use merged::negated;
pub(super) use names::{Around, Inner, Member, Names, Role, Star, Used, names, names_in_rules};
use ra_ap_syntax::ast::{self, HasGenericParams, HasName};
use ra_ap_syntax::{AstNode, SyntaxNode};
use std::collections::{BTreeMap, BTreeSet};
pub(super) use std_traits::{Functions, functions, functions_in, functions_of_all};
pub(super) use text::{Line, lines, lint_levels, with_line_behind, with_lines, with_lines_in};
pub(super) use tokens::{TokenPath, conditional, imports, paths, tokens};
pub(super) use traits::is_trait_at_most;
pub(super) use types::{Closed, Doubt, Needs, Wanted};
pub(super) use ways::{Way, declared};

/// An item that goes from one module to another.
pub(super) struct Moving<'m> {
    pub world: &'m World<'m>,
    pub old: &'m Place,
    pub new: &'m Place,
    pub item: &'m Named,
    /// What the two files are called in a message.
    pub called: (&'m str, &'m str),
    /// For which builds the item is there and the new module is not only.
    pub conditions: &'m [String],
    /// The names of which the analyzer has told that they are not the same.
    pub different: &'m BTreeSet<String>,
    /// The line of the new module stays where it is. Otherwise it can go behind a macro.
    pub is_placed: bool,
}

impl Moving<'_> {
    /// What the item at `node` of the old file needs in the new module, and the `head` of an `impl`
    /// that goes with it.
    pub fn needs(&self, node: &SyntaxNode, head: Option<&ast::Impl>) -> Needs {
        let is_constant = |name: &str| {
            let found = self.world.lookup(self.old, name, VALUE);
            // One that nobody here knows can come from a macro. A variable has small letters.
            let is_large = found.is_empty() && name.starts_with(char::is_uppercase);
            is_large || found.iter().any(|it| it.target.is_constant())
        };
        let mut needs = Needs::default();
        // `T` of `impl<T> Shop<T>` around a method
        let around = node.ancestors().skip(1).find_map(ast::Impl::cast);
        let list = around.and_then(|it| it.generic_param_list());
        let generics = list.iter().flat_map(|it| it.generic_params());
        let generics = generics.filter_map(|it| match it {
            ast::GenericParam::TypeParam(it) => it.name(),
            ast::GenericParam::ConstParam(it) => it.name(),
            ast::GenericParam::LifetimeParam(_) => None,
        });
        let generics: BTreeSet<String> = generics.map(|it| it.text().to_string()).collect();
        let mut found = names(node, &is_constant);
        let written = self.world.in_macros(self.old, &found);
        self.of_macros(&found, &written, &mut needs);
        let members = written.into_iter().flat_map(|it| it.members);
        found.members.extend(members);
        self.names(found.used, (&found.stars, &generics), &mut needs);
        if let Some(head) = head {
            // It is there without the conditions of the method.
            let item = Named {
                attributes: attributes(head),
                ..self.item.clone()
            };
            let list = head.assoc_item_list().map(|it| range(it.syntax()).start);
            let mut used = names(head.syntax(), &is_constant).used;
            used.retain(|it| list.is_none_or(|list| it.places[0] < list));
            let of_head = Moving {
                item: &item,
                ..*self
            };
            of_head.names(used, (&[], &generics), &mut needs);
        }
        self.traits(&found.members, &mut needs);
        // They stand as in the old file.
        needs
            .imports
            .sort_by_key(|it| it.from.unwrap_or(usize::MAX));
        needs.imports = merged(std::mem::take(&mut needs.imports));
        self.without_doubled(&mut needs.imports);
        let here = self.world.conditions_of(self.new);
        for all in [&mut needs.imports, &mut needs.traits] {
            all.retain(|it| !is_never(&[here.as_slice(), &it.conditions].concat()));
        }
        self.links(node, &mut needs);
        let files = [self.old, self.new].map(|it| it.file.owner.file.as_path());
        needs.edits.extend(included(node, files.into()));
        needs
    }

    /// Takes the import of the function `compile` out beside `use super::compile;`, which brings that as
    /// well as the module of its name.
    fn without_doubled(&self, imports: &mut Vec<Wanted>) {
        let brings = |it: &Wanted| -> BTreeSet<String> {
            let path = it.path.split(" as ").next().unwrap_or(&it.path);
            let is_global = path.starts_with("::");
            let parts = path.trim_start_matches("::").split("::");
            let parts: Vec<String> = parts.map(String::from).collect();
            let found = self.world.follow(self.new, &parts, is_global, u8::MAX);
            found.iter().map(|it| it.target.key()).collect()
        };
        let mut at = 0;
        while at < imports.len() {
            let own = imports[at].clone();
            let is_same = |it: &&Wanted| {
                let is_near = it.name.is_some() && it.name == own.name && it.path != own.path;
                is_near && it.conditions.iter().all(|it| own.conditions.contains(it))
            };
            let known = || brings(&own);
            let is_double = imports.iter().filter(is_same).any(|it| {
                let (known, all) = (known(), brings(it));
                !known.is_empty() && known.is_subset(&all) && known != all
            });
            match is_double {
                true => drop(imports.remove(at)),
                false => at += 1,
            }
        }
    }

    /// The same for the names that the code uses. `generics` are those of the `impl` around it.
    fn names(
        &self,
        used: Vec<Used>,
        (stars, generics): (&[Star], &BTreeSet<String>),
        needs: &mut Needs,
    ) {
        // Each name once, however often the item has it.
        let mut alone: BTreeMap<(String, u8), Vec<Used>> = BTreeMap::new();
        for used in used {
            let first = used.parts[0].as_str();
            match first {
                "self" | "super" | "crate" => self.path(&used, needs),
                // In a module of the item a name is one of that module.
                _ if used.is_global || used.depth > 0 || generics.contains(first) => {}
                _ if self.is_by_star(&used, stars) => {
                    // The star goes along, and what is private to the old module does not.
                    let how = (&used.around, stars);
                    let whole = by_block(self.world, self.old, how, &used.parts);
                    let whole = whole.filter(|(_, is_global)| !is_global);
                    needs
                        .closed
                        .extend(whole.iter().flat_map(|(it, _)| self.closed_on(it)));
                }
                _ => {
                    let key = (first.to_string(), used.kinds);
                    alone.entry(key).or_default().push(used);
                }
            }
        }
        for ((name, kinds), uses) in alone {
            let is_itself = name == self.item.name && kinds & self.item.kinds != 0;
            if !is_itself {
                self.name(&name, (kinds, &uses), needs);
                // `imp::open` of a module that shows it to the one around it alone.
                let paths = uses.iter().filter(|it| it.parts.len() > 1);
                let closed = paths.flat_map(|it| self.closed_on(&it.parts));
                needs.closed.extend(closed);
            }
        }
    }

    /// Whether a star in a block of the item brings the name. It goes along with the item.
    fn is_by_star(&self, used: &Used, stars: &[Star]) -> bool {
        used.around.stars.iter().any(|number| {
            let star = &stars[*number];
            let name = &used.parts[0];
            let path = (star.parts.as_slice(), star.is_global);
            let found = self.world.follow_star(self.old, path, (name, used.kinds));
            // Nobody here knows what another crate has.
            let is_other = |it: &Found| matches!(it.target, Target::Other(_));
            let is_known = found.iter().any(|it| !is_other(it));
            is_known
                || (!found.is_empty() && self.world.lookup(self.old, name, used.kinds).is_empty())
        })
    }

    /// How the new module gets `name`, which the item has from the old one.
    fn name(&self, name: &str, (kinds, uses): (u8, &[Used]), needs: &mut Needs) {
        let is_sure = uses
            .iter()
            .any(|it| matches!(it.role, Role::Plain | Role::Import | Role::Pattern));
        let is_named = is_sure || uses.iter().any(|it| it.is_named(&self.old.file.text));
        let before = self.world.lookup(self.old, name, kinds);
        let mut after = self.world.lookup(self.new, name, kinds);
        let own = before.iter().filter_map(|it| match it.by {
            By::Import(index) | By::Star(index) => Some(&self.old.scope().uses[index]),
            _ => None,
        });
        needs.went_by.extend(own.map(|it| it.parts.join("::")));
        // `use std::str;` brings a module, and `&str` goes on being the type of the language.
        let is_module = |it: &Found| match &it.target {
            Target::Module(_) => true,
            Target::Other(path) => path.ends_with(&format!("::{name}")),
            _ => false,
        };
        let is_by_module = is_of_language(name) && before.iter().chain(&after).all(is_module);
        if is_by_module {
            if before.is_empty() || uses.iter().all(|it| it.parts.len() == 1) {
                return;
            }
            after.retain(|it| before.iter().any(|one| one.target.key() == it.target.key()));
        }
        if before.is_empty() {
            return self.unknown(name, (kinds, is_sure), (uses, &after), needs);
        }
        // `use crate::check;` has the macro wherever that stands.
        let is_by_order = |it: &Found| {
            let is_near = !matches!(it.by, By::Import(_) | By::Star(_) | By::Call);
            is_near && it.target.item().is_some_and(|it| it.is_by_order())
        };
        if before.iter().any(is_by_order) {
            needs.macros.push(name.to_string());
        }
        let is_other = |it: &&Found| !before.iter().any(|one| one.target.is(&it.target));
        let mut others = after.iter().filter(is_other);
        if let Some(other) = others.next() {
            let is_by_star = matches!(other.by, By::Star(_));
            // An import by name hides what a star brings, and nobody there uses that.
            if !(is_by_star && others.all(|it| matches!(it.by, By::Star(_))))
                || self.is_used_there(name, &after)
            {
                let is_outer = |it: &Found| matches!(it.target, Target::Other(_));
                let is_doubt = is_outer(other)
                    && before.iter().any(is_outer)
                    && !self.different.contains(name);
                if is_doubt || !self.by_path(name, uses, &before, needs) {
                    self.another(name, uses, other.by, is_doubt, needs);
                }
                return;
            }
        }
        // `use std::io::Result;` would take the place of the `Result` that the others there mean.
        let is_hiding = self.is_prelude(name) && !is_by_module && after.is_empty();
        if is_hiding
            && self.is_used_there(name, &before)
            && self.by_path(name, uses, &before, needs)
        {
            return;
        }
        // An import of the module `parse` for the function `parse` brings that one too.
        if name == self.item.name && self.by_path(name, uses, &before, needs) {
            return;
        }
        for one in &before {
            let same = || {
                let key = one.target.key();
                after.iter().filter(move |it| it.target.key() == key)
            };
            let mut wanted = self.wanted_under(one, &common(uses.iter().map(|it| &it.around)));
            let is_there = |it: &Found| it.conditions.iter().all(|it| wanted.contains(it));
            if same().any(is_there) {
                continue;
            }
            // It is there for some builds, and this import is for the others.
            for it in same().flat_map(|it| &it.conditions) {
                wanted.extend(negated(it).filter(|it| !wanted.contains(it)));
            }
            let (way, closed) = self.way(name, one);
            match way {
                Way::Path(path) => {
                    let wanted = Wanted {
                        name: Some(name.to_string()),
                        path,
                        conditions: wanted,
                        from: match one.by {
                            By::Import(index) => Some(index),
                            _ => None,
                        },
                    };
                    match closed {
                        // What a macro gets can be something else than that item.
                        Some(closed) if !is_named => needs.guesses.push((wanted, closed)),
                        closed => {
                            needs.closed.extend(closed);
                            needs.imports.push(wanted);
                        }
                    }
                }
                Way::Closed if is_sure => {
                    needs.problems.push(self.is_closed(name));
                }
                Way::Closed | Way::Free => {}
            }
        }
    }

    /// The conditions of an import for the item: those of what it needs, those of the code `around`,
    /// and its own.
    fn wanted_under(&self, one: &Found, around: &[String]) -> Vec<String> {
        self.wanted(one.conditions.iter().chain(around))
    }

    fn wanted<'c>(&'c self, needed: impl Iterator<Item = &'c String>) -> Vec<String> {
        let own = conditions(&self.item.attributes).chain(self.conditions);
        let here = self.world.conditions_of(self.new);
        let test = is_test(&self.item.attributes).then(|| "#[cfg(test)]".to_string());
        let all = needed.chain(own).cloned().chain(test);
        let mut found: Vec<String> = Vec::new();
        for it in all.filter(|it| !here.contains(it) && is_plain(it)) {
            if !found.contains(&it) {
                found.push(it);
            }
        }
        without_implied(found, &here)
    }
}

/// The conditions that all of the code has.
pub(super) fn common<'a>(all: impl IntoIterator<Item = &'a Around>) -> Vec<String> {
    let mut all = all.into_iter();
    let first = all.next().map(|it| it.conditions.clone());
    all.fold(first.unwrap_or_default(), |mut common, it| {
        common.retain(|one| it.conditions.contains(one));
        common
    })
}

#[cfg(test)]
mod tests;
