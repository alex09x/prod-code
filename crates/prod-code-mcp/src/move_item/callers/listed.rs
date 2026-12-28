/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The places that the analyzer lists and the text does not explain: the body of a macro, or an
//! answer about a file that has changed.

use super::{Callers, Texts};
use crate::move_item::item::{display, offset_of};
use crate::move_item::needs::{Role, names, paths, tokens};
use crate::move_item::rust_syntax::unwrapped;
use crate::move_item::uses::{Position, requalify};
use crate::move_item::world::{Place, TYPE, Target, module_at};
use anyhow::{Context, Result};
use ra_ap_syntax::{AstNode, ast};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The lines that have gone from the old file: the first one and their number.
pub(in crate::move_item) struct Hole<'h> {
    pub file: &'h Path,
    pub start: u32,
    pub lines: u32,
}

#[derive(Default)]
pub(in crate::move_item) struct Listed {
    /// The places where the file does not have the name.
    pub unmatched: Vec<String>,
    /// The files in which such code has the name alone.
    pub bare: BTreeSet<PathBuf>,
    pub notes: Vec<String>,
    /// Why the move is wrong.
    pub problems: Vec<String>,
}

impl Callers<'_> {
    /// Writes the new path at the places of `by_file` that no name in the code explains. They are in
    /// `texts`, or in the files as they are.
    pub fn listed(
        &self,
        by_file: &BTreeMap<PathBuf, Vec<Position>>,
        hole: &Hole,
        texts: &mut Texts,
    ) -> Result<Listed> {
        let mut found = Listed::default();
        let to = &self.to[0].file;
        for (path, positions) in by_file.iter().filter(|(path, _)| *path != to) {
            // Taken as empty, the file would be written back as only its new imports (#446).
            let current = match texts.get(path) {
                Some(text) => text.clone(),
                None => std::fs::read_to_string(path).with_context(|| {
                    format!(
                        "cannot read {}, where the analyzer reports a use of `{}`; nothing was \
                         planned",
                        path.display(),
                        self.name
                    )
                })?,
            };
            let known = self.known(path, &current);
            let mut left = Vec::new();
            for (line, column) in positions {
                let at = offset_of(&current, *line, *column);
                if at.is_some_and(|it| known.contains(&it)) {
                    continue;
                }
                // The message is about the file as it is, not about the one without the item.
                let is_below = path == hole.file && *line >= hole.start;
                let line_there = if is_below { line + hole.lines } else { *line };
                let site = format!("{}:{line_there}:{column}", display(self.root, path));
                let is_name = |at: usize| {
                    let behind = current[at..].strip_prefix(self.name);
                    let is_word = |c: char| c.is_alphanumeric() || c == '_';
                    behind.is_some_and(|it| !it.starts_with(is_word))
                };
                match at {
                    None => {
                        let why = "the position is not in the file";
                        found.unmatched.push(format!("{site} ({why})"));
                    }
                    // `a` of `a::One`, where a star in `a` shows the variants of the enum
                    Some(at) if !is_name(at) && self.explains(path, &current, at) => {}
                    Some(at) if !is_name(at) => {
                        let why = crate::signature::not_the_name(&current, at, self.name);
                        found.unmatched.push(format!("{site} ({why})"));
                    }
                    Some(_) => left.push((*line, *column)),
                }
            }
            if left.is_empty() {
                continue;
            }
            if self.graph.of_file(path).next().is_none() {
                let called = display(self.root, path);
                match self.included_by(path) {
                    Some(by) => found.problems.push(format!(
                        "{called} uses `{}`, and {} takes it in with `include!`: change it there first",
                        self.name,
                        display(self.root, &by)
                    )),
                    None => found.problems.push(super::is_unknown(&called, self.name)),
                }
                continue;
            }
            let owners = self.graph.users(path, self.to)?;
            let prefix = self.graph.caller_spelling(&owners, &self.homes(self.to))?;
            let changed = requalify(&current, (&left, &[]), self.name, &prefix);
            if changed.bare > 0 {
                found.bare.insert(path.clone());
            }
            texts.insert(path.clone(), changed.text);
        }
        Ok(found)
    }

    /// Whether the name at that place is a part of a path which leads somewhere else.
    fn explains(&self, file: &Path, text: &str, at: usize) -> bool {
        let Ok(owners) = self.graph.users(file, self.to) else {
            return false;
        };
        let modules = self.modules(&self.before, &owners[0]);
        let tree = unwrapped(text, owners[0].edition).tree;
        let found = names(tree.syntax(), &|_| false);
        let mut all = found.used.iter().chain(&found.by_import);
        all.any(|it| {
            let index = it.places.iter().rposition(|it| *it == at);
            let index = index.filter(|index| *index + 1 < it.parts.len());
            let around = modules.iter().filter(|it| it.scope().span.contains(&at));
            let place = around.min_by_key(|it| it.scope().span.len());
            index.zip(place).is_some_and(|(index, place)| {
                let parts = &it.parts[..=index];
                let found = self.before.follow_in_code(place, parts, it.is_global, TYPE);
                !found.is_empty()
            })
        })
    }

    /// Whether a macro gets the name in tokens that nobody here can explain. `call!(a::take)` seems to
    /// name something of a crate `a`.
    pub(super) fn is_in_tokens(&self, modules: &[Place], text: &str) -> bool {
        let Some(first) = modules.first() else {
            return false;
        };
        let places = self.places_of_name(modules, text);
        let tree = unwrapped(text, first.file.edition).tree;
        let lists = tree.syntax().descendants().filter_map(ast::TokenTree::cast);
        // The inner ones are a part of these.
        let lists = lists.filter(|it| {
            let around = it.syntax().parent();
            !around.is_some_and(|it| ast::TokenTree::can_cast(it.kind()))
        });
        let mut found = lists.flat_map(|it| paths(&tokens(it.syntax())));
        found.any(|it| {
            let index = it.parts.iter().position(|it| it == self.name);
            let Some(index) = index.filter(|_| !it.is_of_macro) else {
                return false;
            };
            let at = it.places[index];
            let is_known = places.0.iter().any(|it| it.at == at);
            let place = module_at(modules, at).unwrap_or(first);
            let leads = || {
                let parts = &it.parts[..=index];
                let found = self
                    .before
                    .follow_in_code(place, parts, it.is_global, u8::MAX);
                found
                    .iter()
                    .any(|it| !matches!(it.target, Target::Other(_)))
            };
            !is_known && !leads()
        })
    }

    /// Whether code has the name from somewhere that nobody here knows: `b::take()` in a function that
    /// calls a macro with an import in it, or that has a module in its body.
    pub(super) fn is_unknown(&self, modules: &[Place], text: &str) -> bool {
        let Some(first) = modules.first() else {
            return false;
        };
        let tree = unwrapped(text, first.file.edition).tree;
        let name = self.name;
        let key = format!("::{name}");
        let used = names(tree.syntax(), &|_| false).used;
        let places = self.places_of_name(modules, text);
        let mut inside = used.iter().filter(|it| {
            let place = module_at(modules, it.places[0]).unwrap_or(first);
            it.depth > place.module().len() - first.module().len()
        });
        let is_lost = inside.any(|it| {
            let parts = it.parts.iter().zip(&it.places);
            let mut own = parts.filter(|(part, _)| *part == name);
            own.any(|(_, at)| !places.0.iter().any(|it| it.at == *at))
        });
        if is_lost || !text.contains('!') {
            return is_lost;
        }
        let mut own = used.iter().filter(|it| {
            let is_head = it.parts[0] == name && it.role != Role::Import && !it.is_global;
            is_head && (it.parts.len() > 1 || !self.shape.is_module)
        });
        own.any(|it| {
            let place = module_at(modules, it.places[0]).unwrap_or(first);
            let kinds = if it.parts.len() > 1 { TYPE } else { it.kinds };
            let found = self
                .before
                .follow_in_code(place, &it.parts[..1], false, kinds);
            found.iter().all(|it| it.target.key() == key)
        })
    }

    /// The file that has `include!("..")` of this one.
    fn included_by(&self, file: &Path) -> Option<PathBuf> {
        let name = file.file_name()?.to_str()?;
        let mut nodes = self.graph.nodes.iter();
        let node = nodes.find(|it| {
            let text = self.graph.disk.text(&it.file);
            let mut calls = text.iter().flat_map(|it| it.split("include!").skip(1));
            calls.any(|it| it.split(')').next().is_some_and(|it| it.contains(name)))
        });
        Some(node?.file.clone())
    }

    /// The places in the `text` of a file that name the item, or something else that has its name. The
    /// analyzer guesses in code that it does not compile.
    fn known(&self, file: &Path, text: &str) -> BTreeSet<usize> {
        let Ok(owners) = self.graph.users(file, self.to) else {
            return BTreeSet::new();
        };
        let modules = self.modules(&self.before, &owners[0]);
        let places = self.places_of_name(&modules, text);
        let mut known = places.1.clone();
        known.extend(places.0.iter().map(|it| it.at));
        if let Some(first) = modules.first() {
            let tree = unwrapped(text, first.file.edition).tree;
            let is_constant = |it: &str| self.shape.is_constant && it == self.name;
            known.extend(names(tree.syntax(), &is_constant).by_block);
        }
        known
    }
}
