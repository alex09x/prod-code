/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The private fields and functions of a type that stays in its file, which the moved code goes on
//! using from another module.

use super::members::Members;
use super::{Fields, plain, written_at};
use crate::move_item::check::Finding;
use crate::move_item::execute::{Job, Written};
use crate::move_item::needs::Closed;
use crate::move_item::rust_syntax::{range, unwrapped, visibility};
use crate::move_item::visibility::for_module;
use crate::move_item::world::{TYPE, Target, World, module_at};
use ra_ap_syntax::ast::{self, HasName};
use ra_ap_syntax::{AstNode, SyntaxNode};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::PathBuf;

/// What the moved code uses of such types.
#[derive(Debug, Default)]
pub(super) struct Wanted {
    /// The fields of a struct, by its path from the crate on. `None` stands for all of them.
    fields: BTreeMap<Vec<String>, Option<Fields>>,
    /// The same as far as code for other builds can use them.
    guessed: BTreeMap<Vec<String>, Fields>,
    pub(super) members: Members,
}

impl Wanted {
    pub(super) fn add(&mut self, of: Vec<String>, fields: Option<Fields>) {
        let known = self.fields.entry(of).or_insert_with(|| Some(Fields::new()));
        match (known.as_mut(), fields) {
            (Some(known), Some(more)) => known.extend(more),
            _ => *known = None,
        }
    }

    pub(super) fn can_use(&mut self, of: Vec<String>, fields: Fields) {
        self.guessed.entry(of).or_default().extend(fields);
    }
}

/// The visibility `word` in front of what is narrower.
pub(in crate::move_item) fn wider(node: &SyntaxNode, at: usize, word: &str) -> Option<Change> {
    match node.children().find_map(ast::Visibility::cast) {
        None => Some((at..at, format!("{word} "))),
        Some(own)
            if matches!(
                own.syntax().text().to_string().as_str(),
                "pub" | "pub(crate)"
            ) =>
        {
            None
        }
        Some(own) => Some((range(own.syntax()), word.to_string())),
    }
}

/// A place in a text, and what is to stand there.
type Change = (Range<usize>, String);

/// The changes that open the `wanted` fields of a struct or a union, as far as they are not `is_open`,
/// each with the name of the field.
fn of_fields(
    item: &SyntaxNode,
    wanted: &Option<Fields>,
    is_open: &dyn Fn(Option<&str>) -> bool,
    word: &str,
) -> Vec<(String, Change)> {
    let wider = |name: String, node: &SyntaxNode, at: usize| {
        let change = match is_open(visibility(node).as_deref()) {
            true => None,
            false => wider(node, at, word),
        };
        change.map(|it| (name, it))
    };
    let is_wanted = |name: &str| wanted.as_ref().is_none_or(|it| it.contains(name));
    let list = match ast::Item::cast(item.clone()) {
        Some(ast::Item::Struct(it)) => it.field_list(),
        Some(ast::Item::Union(it)) => it.record_field_list().map(ast::FieldList::RecordFieldList),
        _ => None,
    };
    match list {
        Some(ast::FieldList::RecordFieldList(list)) => {
            let fields = list.fields().filter_map(|it| {
                let name = it.name()?;
                let own = plain(name.text());
                is_wanted(&own).then(|| wider(own, it.syntax(), range(name.syntax()).start))?
            });
            fields.collect()
        }
        Some(ast::FieldList::TupleFieldList(list)) => {
            let fields = list.fields().enumerate().filter_map(|(at, it)| {
                let own = at.to_string();
                is_wanted(&own).then(|| wider(own, it.syntax(), range(it.ty()?.syntax()).start))?
            });
            fields.collect()
        }
        None => Vec::new(),
    }
}

/// Opens what is `wanted`. True when there was something.
pub(super) fn open(job: &Job, written: &mut Written, wanted: &Wanted) -> bool {
    let world = job.plan.after(&written.texts);
    let (from, to) = (&job.plan.from[0], &job.plan.to[0]);
    let mut edits: BTreeMap<PathBuf, Vec<Change>> = BTreeMap::new();
    let mut notes = Vec::new();
    let target = job.called(job.target);
    let sure = wanted
        .fields
        .iter()
        .map(|(path, it)| (path, it.clone(), true));
    let guessed = wanted.guessed.iter().map(|(path, it)| {
        let sure = wanted.fields.get(path);
        let left = it.iter().filter(|name| match sure {
            Some(Some(sure)) => !sure.contains(*name),
            Some(None) => false,
            None => true,
        });
        (path, Some(left.cloned().collect::<Fields>()), false)
    });
    for (path, fields, is_sure) in sure.chain(guessed) {
        let Some((name, module)) = path.split_last() else {
            continue;
        };
        // What is private to a module is open to those below it.
        if to.module.segments.starts_with(module) {
            continue;
        }
        let there = world.places(&to.identity, &to.module.segments);
        let word = for_module(module, &to.module.segments);
        for place in world.places(&from.identity, module) {
            let is_open = |visibility: Option<&str>| {
                let mut there = there.iter();
                there.all(|it| world.is_open(visibility, &place, it))
            };
            let file = place.file.owner.file.clone();
            let items = place.scope().items.iter();
            for item in items.filter(|it| it.name == *name && it.kinds & TYPE != 0) {
                let tree = unwrapped(&place.file.text, place.file.edition).tree;
                let mut nodes = tree.syntax().descendants();
                let node = nodes
                    .find(|it| ast::Item::can_cast(it.kind()) && range(it).end == item.span.end);
                let changes = node.map(|it| of_fields(&it, &fields, &is_open, word));
                let changes = changes.unwrap_or_default();
                if !changes.is_empty() {
                    written.opened.insert(name.clone());
                    let why = match is_sure {
                        true => "uses them",
                        false => "has code for other builds that can use them",
                    };
                    notes.push(format!(
                        "{}: private fields of `{name}` are now `{word}`, as {target} {why}",
                        job.called(&file)
                    ));
                }
                let names = changes
                    .iter()
                    .map(|(field, _)| (name.clone(), field.clone()));
                written.open_fields.extend(names);
                let changes = changes.into_iter().map(|(_, it)| it);
                edits.entry(file.clone()).or_default().extend(changes);
            }
        }
    }
    if !wanted.members.is_empty() {
        let mut names: BTreeMap<(PathBuf, String), BTreeSet<String>> = BTreeMap::new();
        for it in wanted.members.closed(job, &world) {
            let word = it.edit.1.trim().to_string();
            let own = names.entry((it.file.clone(), word)).or_default();
            own.insert(format!("`{}::{}`", it.of, it.name));
            written.opened.insert(it.name.clone());
            written.open_functions.insert((it.of, it.name));
            edits.entry(it.file).or_default().push(it.edit);
        }
        notes.extend(names.into_iter().map(|((file, word), names)| {
            let names: Vec<String> = names.into_iter().collect();
            let called = job.called(&file);
            let names = names.join(", ");
            format!("{called}: {names} can be called from {target} now, with `{word}`")
        }));
    }
    let mut is_any = false;
    for (file, mut changes) in edits {
        let mut text = world.text(&file).unwrap_or_default().to_string();
        changes.sort_by_key(|(it, _)| it.start);
        changes.dedup();
        is_any |= !changes.is_empty();
        for (span, by) in changes.into_iter().rev() {
            text.replace_range(span, &by);
        }
        written.texts.insert(file, text);
    }
    written.notes.extend(notes);
    is_any
}

/// Opens the types that something shows which more code can have now: "type `State` is more private
/// than the item `size`".
pub(super) fn shown(job: &Job, written: &mut Written, found: &[Finding]) -> bool {
    let world = job.plan.after(&written.texts);
    let mut closed = private_types(job, &world, found);
    for it in found {
        if !matches!(
            it.code.as_str(),
            "private_interfaces" | "private_bounds" | "E0446"
        ) {
            continue;
        }
        let first = it.message.split(": ").next().unwrap_or_default();
        let mut quoted = first.split('`').skip(1).step_by(2);
        let (Some(of), by) = (quoted.next(), quoted.next()) else {
            continue;
        };
        // It can have been so before the move.
        let is_ours = by.is_none_or(|it| {
            let mut names = it.split("::");
            names.any(|it| it == job.name || written.opened.contains(it))
        });
        let Some(text) = world.text(&it.file).filter(|_| is_ours) else {
            continue;
        };
        let at = crate::signature::offset_of(&text, it.line, it.column).unwrap_or(0);
        let mut tops = world.nodes_of(&it.file).filter(|it| it.scope.start == 0);
        let modules = tops.next().and_then(|it| world.top(it));
        let modules = modules.map_or(Vec::new(), |it| it.siblings());
        let Some(place) = module_at(&modules, at) else {
            continue;
        };
        let of = of.split('<').next().unwrap_or(of);
        let parts: Vec<String> = of.split("::").map(plain).collect();
        let last = parts.last().cloned().into_iter().collect::<Vec<_>>();
        let named = world.follow_in_code(place, &parts, false, TYPE);
        let near = world.follow_in_code(place, &last, false, TYPE);
        for it in named.iter().chain(&near) {
            if let Target::Item(home, index) = &it.target
                && home.krate() == job.plan.from[0].identity
            {
                let item = &home.scope().items[*index];
                closed.push(Closed {
                    module: home.module().to_vec(),
                    name: item.name.clone(),
                    kinds: TYPE,
                    is_shown: true,
                });
            }
        }
    }
    let why = "what others can have shows it";
    crate::move_item::opened::opened_to_all(job, (&closed, why), written)
}

/// The types that the moved code has without a word of theirs: "type `num::state::State` is private".
fn private_types(job: &Job, world: &World, found: &[Finding]) -> Vec<Closed> {
    let is_ours = |it: &Finding| it.file == job.target || job.plan.is_moved(&it.file);
    let own = found.iter().filter(|it| it.is_error && is_ours(it));
    let told = own.filter_map(|it| {
        let rest = it.message.strip_prefix("type `")?;
        let (path, rest) = rest.split_once('`')?;
        rest.trim_start().starts_with("is private").then_some(path)
    });
    let closed = told.filter_map(|it| {
        let path = it
            .split('<')
            .next()
            .unwrap_or(it)
            .trim_start_matches("crate::");
        let path: Vec<String> = path.split("::").map(plain).collect();
        let (name, module) = path.split_last()?;
        let homes = world.places(&job.plan.from[0].identity, module);
        let mut items = homes.iter().flat_map(|it| &it.scope().items);
        let is_there = items.any(|it| it.name == *name && it.kinds & TYPE != 0);
        is_there.then(|| Closed {
            module: module.to_vec(),
            name: name.clone(),
            kinds: TYPE,
            is_shown: false,
        })
    });
    closed.collect()
}

/// Opens the fields and functions that the compiler does not let the moved code use.
pub(super) fn opened(job: &Job, written: &mut Written, found: &[Finding]) -> bool {
    let mut wanted = Wanted::default();
    let world = job.plan.after(&written.texts);
    let old = &job.plan.from[0].module.segments;
    // `a::Shelf`, or the name alone when no other type has it.
    let path_of = |told: &str| -> Option<Vec<String>> {
        let told = told.split('<').next().unwrap_or(told);
        let path: Vec<String> = told.split("::").map(plain).collect();
        let (name, above) = path.split_last()?;
        let near = [old.as_slice(), std::slice::from_ref(name)].concat();
        let has = |path: &[String]| {
            let Some((name, module)) = path.split_last() else {
                return false;
            };
            let places = world.places(&job.plan.from[0].identity, module);
            places
                .iter()
                .any(|it| it.scope().items.iter().any(|it| it.name == *name))
        };
        if !above.is_empty() && has(&path) {
            return Some(path);
        }
        (near != [old.as_slice(), std::slice::from_ref(&job.name)].concat() && has(&near))
            .then_some(near)
    };
    let is_ours = |it: &Finding| it.file == job.target || job.plan.is_moved(&it.file);
    for it in found.iter().filter(|it| it.is_error && is_ours(it)) {
        let first = it.message.lines().next().unwrap_or_default();
        let quoted = |text: &str| -> Vec<String> {
            text.split('`')
                .skip(1)
                .step_by(2)
                .map(String::from)
                .collect()
        };
        match it.code.as_str() {
            // "fields `cur` and `buf` of struct `a::Shelf` are private"
            "E0616" | "E0451" if first.starts_with("field") => {
                let Some((fields, of)) = first.split_once(" of ") else {
                    continue;
                };
                let all = fields.contains("more") || fields.contains("other");
                let fields = quoted(fields).iter().map(|it| plain(it)).collect();
                let of = quoted(of).first().and_then(|it| path_of(it));
                if let Some(of) = of {
                    wanted.add(of, (!all).then_some(fields));
                }
            }
            // "cannot initialize a tuple struct which contains private fields"
            "E0423" | "E0532" if first.contains("which contains private") => {
                let path = written_at(written, it);
                if let Some(of) = path_of(&path.join("::")) {
                    wanted.add(of, None);
                }
            }
            // "tuple struct constructor `Id` is private", "cannot find value `Id` in this scope:
            // constructor is not visible here due to private fields"
            "E0603" | "E0423" if first.contains("constructor") => {
                if let Some(of) = quoted(first).first().and_then(|it| path_of(it)) {
                    wanted.add(of, None);
                }
            }
            // "method `secret` is private", "associated function `new` is private"
            "E0624" => {
                let names = quoted(first).into_iter().take(1);
                wanted.members.told.extend(names.map(|it| plain(&it)));
            }
            _ => {}
        }
    }
    open(job, written, &wanted)
}
