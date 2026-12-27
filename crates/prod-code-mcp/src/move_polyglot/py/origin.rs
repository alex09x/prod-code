/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Where the old file has the names from that an item needs.

use std::ops::Range;

use super::bound::local_of;
use super::item::names_of;
use super::known::is_builtin;
use super::module::{Entry, Import, Place};
use super::read::{Source, all, field, fields, read, span, statements};
use super::rewrite::Planner;
use super::steps::is_for_main;

/// How the old file has a name that the item needs.
pub(super) enum Origin {
    /// It is one of Python itself, or nobody knows.
    Nothing,
    Import(Vec<(Import, Entry)>),
    /// Its own code declares it, or gives it a value here and there.
    Own,
    /// A `try` or an `if` with nothing but imports and plain values, at that place, or a logger that
    /// each module makes for itself.
    Block(Range<usize>),
    /// An import, and such a block that can put something else in its place.
    Both(Vec<(Import, Entry)>, Range<usize>),
}

/// The place of `logger = logging.getLogger(__name__)` when `name` is that.
fn logger_of(source: &Source, name: &str) -> Option<Range<usize>> {
    let body = statements(source.root).into_iter();
    let mut own = body.filter(|it| names_of(source, *it) == [name]);
    let only = own.next().filter(|_| own.next().is_none())?;
    let text = source.text_of(only);
    text.contains("getLogger(__name__)").then(|| span(only))
}

/// The block at the top of a file that gives `name` another value when it can.
fn block_behind(source: &Source, name: &str) -> Option<Range<usize>> {
    let body = statements(source.root);
    let mut blocks = body.iter().filter(|it| {
        let is_choice = matches!(it.kind(), "try_statement" | "if_statement");
        let is_program = is_for_main(source, field(**it, "condition"));
        is_choice && !is_program && super::code::imported_in(source, **it).contains(&name)
    });
    blocks.next().map(|it| span(*it))
}

/// The `try` or `if` at the top of a file in which alone `name` gets its value, when it has only
/// imports and plain values.
fn block_of(source: &Source, name: &str) -> Option<Range<usize>> {
    let body = statements(source.root);
    let mut binding = body.iter().filter(|it| {
        let names = names_of(source, **it);
        let imports = all(**it)
            .into_iter()
            .filter(|it| it.kind().starts_with("import"));
        let mut locals = imports.flat_map(|it| fields(it, "name"));
        names.contains(&name)
            || locals.any(|it| local_of(it).is_some_and(|it| source.text_of(it) == name))
    });
    let block = binding.next().filter(|_| binding.next().is_none())?;
    let is_choice = matches!(block.kind(), "try_statement" | "if_statement");
    let is_plain = all(*block)
        .into_iter()
        .filter(|it| it.kind() == "block")
        .all(|it| {
            statements(it).into_iter().all(|it| match it.kind() {
                "expression_statement" => {
                    let value = it.named_child(0).and_then(|it| field(it, "right"));
                    value.is_some_and(|it| all(it).iter().all(|it| it.kind() != "call"))
                }
                kind => {
                    kind.starts_with("import")
                        || matches!(kind, "pass_statement" | "if_statement" | "try_statement")
                }
            })
        });
    // Plain values alone are those of the old file, and it goes on having them.
    let mut inside = all(*block).into_iter();
    let has_import = inside.any(|it| it.kind().starts_with("import"));
    let is_program = is_for_main(source, field(*block, "condition"));
    (is_choice && is_plain && has_import && !is_program).then(|| span(*block))
}

impl Planner<'_> {
    /// Where the old file has `name` from.
    pub fn source_of(&self, name: &str) -> Origin {
        let imports = self.module.import_of(name);
        let top = imports.iter().filter(|(it, _)| it.place == Place::Top);
        let mut found: Vec<_> = top.cloned().collect();
        let is_own = self.module.own.contains_key(name);
        if found.is_empty() && !is_own {
            found = imports
                .iter()
                .filter(|(it, _)| it.place == Place::Types)
                .cloned()
                .collect();
        }
        if !found.is_empty() && !is_own {
            // `import a.b` and `import a.c` bind the same `a`. Of other imports the last one counts.
            let is_part = |(it, entry): &(&Import, &Entry)| it.module.is_none() && !entry.has_alias;
            let is_shared = found.last().is_some_and(is_part);
            let of_item = |entry: &Entry| {
                let text = &self.text[self.route.item.lines.clone()];
                text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'))
                    .any(|it| it == entry.name || it.starts_with(&format!("{}.", entry.name)))
            };
            let plain = found
                .iter()
                .filter(|it| is_shared && is_part(it) && of_item(it.1));
            let plain: Vec<_> = plain.cloned().collect();
            let found = if plain.is_empty() {
                found[found.len() - 1..].to_vec()
            } else {
                plain
            };
            let found = found
                .into_iter()
                .map(|(it, entry)| (it.clone(), entry.clone()));
            let found: Vec<_> = found.collect();
            // Of two imports of one name the last one counts, when it works.
            let is_guarded = |(it, _): &(&Import, &Entry)| matches!(it.place, Place::Guarded(_));
            let has_other = found[0].0.place == Place::Top && imports.iter().any(is_guarded);
            let block = read(self.text, |source| block_behind(source, name));
            return match block.filter(|_| has_other) {
                Some(block) => Origin::Both(found, block),
                None => Origin::Import(found),
            };
        }
        if imports.is_empty() && is_own {
            // One in a `try` can be the way to have something of another package.
            let block = read(self.text, |source| {
                block_of(source, name).or_else(|| logger_of(source, name))
            });
            return block.map_or(Origin::Own, Origin::Block);
        }
        if !imports.is_empty() {
            let block = read(self.text, |source| block_of(source, name));
            return block.map_or(Origin::Own, Origin::Block);
        }
        let entry = |name: &str| Entry {
            span: 0..0,
            name: name.to_string(),
            local: name.to_string(),
            has_alias: false,
        };
        if let Some(star) = self.before.star_of(self.route.old, name) {
            return Origin::Import(vec![(star, entry(name))]);
        }
        if is_builtin(name) {
            return Origin::Nothing;
        }
        // Nobody knows which star from outside brings it.
        let (files, old) = (self.route.files, self.route.old);
        let stars = self.module.imports.iter().filter(|it| it.is_star);
        let outside = stars.filter(|it| files.find(old, &it.written).is_none());
        let outside: Vec<_> = outside.map(|it| (it.clone(), entry("*"))).collect();
        match outside.is_empty() {
            true => Origin::Nothing,
            false => Origin::Import(outside),
        }
    }
}
