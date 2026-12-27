/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The private functions and constants of types, which the moved code goes on calling.

use super::plain;
use super::stays::wider;
use crate::move_item::execute::Job;
use crate::move_item::ownership::Owner;
use crate::move_item::rust_syntax::{range, unwrapped, visibility};
use crate::move_item::visibility::for_module;
use crate::move_item::world::{Place, World, module_at};
use ra_ap_syntax::ast::{self, HasName};
use ra_ap_syntax::{AstNode, SyntaxNode};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::PathBuf;

/// The members that the moved code has, by their names.
#[derive(Debug, Default)]
pub(super) struct Members {
    /// Those of the types with these paths.
    pub of: BTreeMap<Vec<String>, BTreeSet<String>>,
    /// Those that the analyzer has told, by the file, the type and the name.
    pub known: BTreeSet<(PathBuf, String, String)>,
    /// Those of which the compiler tells the name alone.
    pub told: BTreeSet<String>,
    /// Those that code can mean which no compiler looks at here. They are looked for in the old file.
    pub guessed: BTreeSet<String>,
}

/// One that the old module could use, and that the new one cannot.
pub(super) struct Closed {
    pub file: PathBuf,
    pub name: String,
    /// The name of its type.
    pub of: String,
    /// What opens it.
    pub edit: (Range<usize>, String),
}

impl Members {
    pub fn is_empty(&self) -> bool {
        let is_empty = self.of.is_empty() && self.known.is_empty();
        is_empty && self.told.is_empty() && self.guessed.is_empty()
    }

    /// Those that have to be opened.
    pub fn closed(&self, job: &Job, world: &World) -> Vec<Closed> {
        let own = &job.plan.from[0].identity;
        let mut closed = Vec::new();
        let old = |it: &Owner| it.file == job.file;
        for (path, names) in &self.of {
            let Some((name, module)) = path.split_last() else {
                continue;
            };
            let places = world.places(own, module);
            let homes: BTreeSet<&PathBuf> = places.iter().map(|it| &it.file.owner.file).collect();
            let mut found = members(job, world, names, |it| old(it) || homes.contains(&it.file));
            found.retain(|it| it.of == *name);
            closed.extend(found);
        }
        for (file, of, name) in &self.known {
            let names = BTreeSet::from([name.clone()]);
            let mut found = members(job, world, &names, |it| it.file == *file);
            found.retain(|it| it.of == *of);
            closed.extend(found);
        }
        closed.extend(members(job, world, &self.guessed, old));
        if self.told.is_empty() {
            return closed;
        }
        let all = members(job, world, &self.told, |_| true);
        for name in &self.told {
            let of_name = all.iter().filter(|it| it.name == *name);
            let (own, others): (Vec<&Closed>, Vec<&Closed>) =
                of_name.partition(|it| it.file == job.file);
            // Of several in other files nobody here knows the one that is meant.
            let found = match (own.is_empty(), others.len()) {
                (false, _) => own,
                (true, 1) => others,
                (true, _) => Vec::new(),
            };
            closed.extend(found.into_iter().map(|it| Closed {
                file: it.file.clone(),
                name: it.name.clone(),
                of: it.of.clone(),
                edit: it.edit.clone(),
            }));
        }
        closed
    }
}

/// The members with one of the `names` in the files of the crate that `is_in` takes.
fn members(
    job: &Job,
    world: &World,
    names: &BTreeSet<String>,
    is_in: impl Fn(&Owner) -> bool,
) -> Vec<Closed> {
    let place = |owner: &Owner| -> Vec<Place> {
        let places = world.places(&owner.identity, &owner.module.segments);
        places
            .into_iter()
            .filter(|it| it.file.owner.file == owner.file)
            .collect()
    };
    let (from, to) = (place(&job.plan.from[0]), place(&job.plan.to[0]));
    let mut found = Vec::new();
    let own = world.nodes().filter(|it| it.scope.start == 0);
    let own = own.filter(|it| it.identity == job.plan.from[0].identity);
    for owner in own.filter(|it| !names.is_empty() && is_in(it)) {
        let text = world.text(&owner.file).unwrap_or_default();
        if !names.iter().any(|it| text.contains(it.as_str())) {
            continue;
        }
        let modules = world.top(owner).map_or(Vec::new(), |it| it.siblings());
        let tree = unwrapped(&text, owner.edition).tree;
        for (of, name, node) in declared(tree.syntax()) {
            if !names.contains(&name) {
                continue;
            }
            let Some(home) = module_at(&modules, range(&node).start) else {
                continue;
            };
            let visibility = visibility(&node);
            let is_open = |it: &Place| world.is_open(visibility.as_deref(), home, it);
            if !from.iter().any(is_open) || to.iter().all(is_open) {
                continue;
            }
            let word = for_module(home.module(), &job.plan.to[0].module.segments);
            if let Some(edit) = wider(&node, first(&node), word) {
                found.push(Closed {
                    file: owner.file.clone(),
                    name,
                    of,
                    edit,
                });
            }
        }
    }
    found
}

/// The functions and constants in the `impl`s of types, each with the names of the type and of itself.
pub(super) fn declared(tree: &SyntaxNode) -> Vec<(String, String, SyntaxNode)> {
    let blocks = tree.descendants().filter_map(ast::Impl::cast);
    let blocks = blocks.filter(|it| it.trait_().is_none());
    let found = blocks.flat_map(|it| {
        let of = match it.self_ty() {
            Some(ast::Type::PathType(it)) => it.path().and_then(|it| it.segment()?.name_ref()),
            _ => None,
        };
        let of = of.map_or(String::new(), |it| plain(it.text()));
        let items = it.assoc_item_list().into_iter();
        let items = items.flat_map(|it| it.assoc_items().collect::<Vec<_>>());
        items.filter_map(move |it| {
            let name = match &it {
                ast::AssocItem::Fn(it) => it.name()?,
                ast::AssocItem::Const(it) => it.name()?,
                _ => return None,
            };
            Some((of.clone(), plain(name.text()), it.syntax().clone()))
        })
    });
    found.collect()
}

/// Where its visibility goes: behind the documentation and the attributes.
fn first(node: &SyntaxNode) -> usize {
    let mut parts = node.children_with_tokens();
    let first = parts.find(|it| {
        let text = it.to_string();
        let is_text = text.starts_with("///") || text.starts_with("/**");
        let is_attribute = it
            .as_node()
            .is_some_and(|it| ast::Attr::can_cast(it.kind()));
        !it.kind().is_trivia() && !is_text && !is_attribute
    });
    first.map_or(range(node).start, |it| it.text_range().start().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::move_item::rust_syntax::parse;
    use ra_ap_syntax::Edition;

    #[test]
    fn a_function_gets_its_visibility_behind_what_stands_above_it() {
        let text = "impl Shelf {\n    /// One.\n    #[inline]\n    const fn one() {}\n    \
                    pub(super) fn two(&self) {}\n    pub fn three() {}\n}\n\
                    impl Clone for Shelf {\n    fn one() {}\n}\n";
        let tree = parse(text, Edition::CURRENT);
        let mut out = text.to_string();
        for (of, _, node) in declared(tree.syntax()).into_iter().rev() {
            assert_eq!(of, "Shelf");
            if let Some((span, by)) = wider(&node, first(&node), "pub(crate)") {
                out.replace_range(span, &by);
            }
        }
        assert_eq!(
            out,
            "impl Shelf {\n    /// One.\n    #[inline]\n    pub(crate) const fn one() {}\n    \
             pub(crate) fn two(&self) {}\n    pub fn three() {}\n}\n\
             impl Clone for Shelf {\n    fn one() {}\n}\n"
        );
    }
}
