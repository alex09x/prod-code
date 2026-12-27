/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A name that is another one in the new module.

use super::known::{is_in_prelude, is_known, path_of};
use super::{Doubt, Moving, Needs, Role, Used, Way, names};
use crate::move_item::rust_syntax::{parse, unwrapped};
use crate::move_item::world::{By, Found, TYPE, Target, VALUE};
use ra_ap_syntax::{AstNode, ast};

impl Moving<'_> {
    /// Whether the crate has `#![no_std]`.
    fn is_without_std(&self) -> bool {
        let roots = self.world.places(self.old.krate(), &[]);
        roots.iter().any(|it| it.file.text.contains("no_std"))
    }

    /// Whether every module of the crate has the name without an import.
    pub(super) fn is_prelude(&self, name: &str) -> bool {
        let edition = self.old.file.edition;
        is_known(name) && is_in_prelude(name, edition, || self.is_without_std())
    }

    /// `std::result::Result` for `Result`, or `core::result::Result` in a crate without `std`.
    pub(super) fn std_path(&self, name: &str) -> Option<String> {
        if self.old.file.edition == ra_ap_syntax::Edition::Edition2015 {
            return None;
        }
        let path = path_of(name)?;
        if !self.is_without_std() {
            return Some(path);
        }
        let roots = self.world.places(self.old.krate(), &[]);
        let module = path.split("::").nth(1).unwrap_or_default();
        let is_alloc = matches!(module, "borrow" | "boxed" | "string" | "vec");
        let mut items = roots.iter().flat_map(|it| &it.scope().items);
        let has_alloc = items.any(|it| it.krate.as_deref() == Some("alloc"));
        match is_alloc {
            true => has_alloc.then(|| path.replacen("std", "alloc", 1)),
            false => Some(path.replacen("std", "core", 1)),
        }
    }

    /// `::util` for the name of a crate, which is what it was `meant` for.
    pub(super) fn crate_path(&self, name: &str, meant: &[Found]) -> Option<String> {
        let is_crate = meant.iter().any(|it| match &it.target {
            Target::Module(it) => it.module().is_empty() && it.krate() != self.old.krate(),
            Target::Other(path) => *path == format!("::{name}"),
            _ => false,
        });
        let is_old = self.old.file.edition == ra_ap_syntax::Edition::Edition2015;
        (is_crate && !is_old).then(|| format!("::{name}"))
    }

    /// Writes the path of what the item has by `name`, as the name alone is something else in the new
    /// module. False when nothing can be written there.
    pub(super) fn by_path(
        &self,
        name: &str,
        uses: &[Used],
        found: &[Found],
        needs: &mut Needs,
    ) -> bool {
        let mut closed = Vec::new();
        let ways = found.iter().map(|it| match self.way(name, it) {
            (Way::Path(path), own) if it.conditions.is_empty() => {
                closed.extend(own);
                Some(path)
            }
            _ => None,
        });
        let Some(ways) = ways.collect::<Option<Vec<String>>>() else {
            return false;
        };
        let path = ways.first().and_then(|it| it.split(" as ").next());
        let is_written = path.is_some_and(|path| {
            ways.iter().all(|it| *it == ways[0]) && self.written_out(name, uses, path, needs)
        });
        if is_written {
            needs.closed.append(&mut closed);
        }
        is_written
    }

    pub(super) fn written_out(
        &self,
        name: &str,
        uses: &[Used],
        path: &str,
        needs: &mut Needs,
    ) -> bool {
        let known = self.world.lookup(self.old, name, VALUE);
        let is_value = known.iter().any(|it| it.target.is_plain_value());
        let text = &self.old.file.text;
        let tree = parse(text, self.old.file.edition);
        // `Shop { size }` is `Shop { size: size }`.
        let is_short = |at: usize| {
            let name = tree.syntax().token_at_offset((at as u32).into());
            let mut around = name.right_biased().into_iter();
            let around = around.find_map(|it| it.parent_ancestors().nth(4));
            around.is_some_and(|it| {
                ast::RecordExprField::cast(it).is_some_and(|it| it.name_ref().is_none())
            })
        };
        // `Buf<SIZE>` is `Buf<{ a::SIZE }>`.
        let is_argument = |it: &Used| {
            let name = tree.syntax().token_at_offset((it.places[0] as u32).into());
            let mut around = name.right_biased().into_iter();
            let around = around.find_map(|it| it.parent_ancestors().nth(4));
            let is_type = around.is_some_and(|it| ast::TypeArg::can_cast(it.kind()));
            it.kinds == TYPE | VALUE && is_type
        };
        // `struct Buf<const N: usize = SIZE>`
        let is_default = |it: &Used| {
            let name = tree.syntax().token_at_offset((it.places[0] as u32).into());
            let around = name.right_biased().into_iter();
            let mut around = around.flat_map(|it| it.parent_ancestors().take(5));
            around.any(|it| ast::ConstArg::can_cast(it.kind()))
        };
        let can = |it: &Used| {
            matches!(it.role, Role::Plain | Role::Pattern | Role::Tokens)
                && text[it.places[0]..].starts_with(name)
        };
        if !uses.iter().all(can) {
            return false;
        }
        for it in uses {
            let at = it.places[0];
            let sign = if is_short(at) {
                format!("{name}: ")
            } else {
                String::new()
            };
            let whole = match is_default(it) || (is_value && is_argument(it)) {
                true => format!("{{ {path} }}"),
                false => format!("{sign}{path}"),
            };
            needs.edits.push((at..at + name.len(), whole));
        }
        needs.notes.push(format!(
            "the item has `{path}` by its path, as `{name}` is another one there"
        ));
        true
    }

    /// The new module has something else by the name, or so it seems.
    pub(super) fn another(
        &self,
        name: &str,
        uses: &[Used],
        by: By,
        is_doubt: bool,
        needs: &mut Needs,
    ) {
        let (old, new) = self.called;
        let problem =
            format!("`{name}` is another one in {new} than in {old}, and the item uses it");
        let import = match by {
            By::Import(index) => self.new.scope().uses.get(index),
            _ => None,
        };
        match import.filter(|_| is_doubt) {
            Some(import) => {
                let leaf = &self.new.file.text[import.leaf.clone()];
                let path = leaf.split(" as ").next().unwrap_or(leaf).trim_end();
                let last = path.rfind("::").map_or(0, |at| at + 2);
                needs.doubts.push(Doubt {
                    name: name.to_string(),
                    places: (uses[0].places[0], import.leaf.start + last),
                });
            }
            None => needs.problems.push(problem),
        }
    }

    /// Whether the code of the new module has the name.
    pub(in crate::move_item) fn is_used_there(&self, name: &str, there: &[Found]) -> bool {
        let file = &self.new.file;
        let tree = unwrapped(&file.text, file.edition).tree;
        let is_constant = there.iter().any(|it| it.target.is_constant());
        let used = names(tree.syntax(), &|it| is_constant && it == name).used;
        used.iter().any(|it| {
            it.parts[0] == name
                && it.role != Role::Import
                && self.new.scope().span.contains(&it.places[0])
        })
    }
}
