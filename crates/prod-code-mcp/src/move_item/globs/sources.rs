/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The files around an item that moves, and which of their modules show it.

use super::Moved;
use super::scopes::{self, Scope, TYPE, Use, is_condition, scopes};
use crate::move_item::ownership::Owner;
use crate::move_item::rust_syntax::{self, module_visibility};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// A file as the move leaves it so far, and what it calls the two modules.
pub(in crate::move_item) struct Source {
    pub file: PathBuf,
    pub(super) text: String,
    pub(super) scopes: Vec<Scope>,
    owners: Vec<Owner>,
    pub(super) from: String,
    pub(super) to: String,
}

/// Whether a module has something else by the name of the item.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Taken {
    No,
    /// In some of the builds, or by an import of which nobody here knows what it brings.
    Perhaps,
    Surely,
}

/// Why a path to the item stays as it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::move_item) enum Kept {
    /// It goes by another module, which goes on showing the item.
    ByOther,
    /// The new module is closed to it, and the old one can show the item.
    ByOld,
}

/// A module in one of the files.
pub(super) type Place<'s> = (&'s Source, &'s Scope);

pub(super) fn is_public(it: &Use) -> bool {
    it.visibility.as_deref() == Some("pub")
}

pub(super) fn conditions(attributes: &[String]) -> impl Iterator<Item = &String> {
    attributes.iter().filter(|it| is_condition(it))
}

impl Moved<'_> {
    /// The files that can show the item to others, and those of the two modules, with their `texts`.
    pub fn sources(&self, texts: &BTreeMap<PathBuf, String>) -> Vec<Source> {
        let of_a_file = self.graph.nodes.iter().filter(|node| node.scope.start == 0);
        let files: BTreeSet<&PathBuf> = of_a_file.map(|node| &node.file).collect();
        let is_one_of_two = |file: &PathBuf| {
            let mut both = self.from.iter().chain(self.to);
            both.any(|it| it.file == *file)
        };
        let mut found = Vec::new();
        for file in files {
            let changed = texts.get(file).cloned();
            let text = changed.unwrap_or_else(|| std::fs::read_to_string(file).unwrap_or_default());
            // The parse is worth it only where one can be, or a module gets another name.
            let mut nodes = self.graph.nodes.iter();
            let mut is_root = || nodes.any(|it| it.file == *file && it.module.segments.is_empty());
            let can_show = text.contains("use")
                && (text.contains('*') || text.contains(self.name) || is_root());
            if can_show || is_one_of_two(file) {
                found.extend(self.source(file, text));
            }
        }
        found
    }

    /// One of them. `None` for a file of a crate that cannot name the two modules.
    pub fn source(&self, file: &Path, text: String) -> Option<Source> {
        let owners = self.graph.owners(file, None).ok()?;
        let edition = rust_syntax::edition(&owners[0].root);
        Some(Source {
            from: self.graph.caller_spelling(&owners, self.from).ok()?,
            to: self.graph.caller_spelling(&owners, self.to).ok()?,
            scopes: scopes(&text, &owners[0].module.segments, edition),
            file: file.to_path_buf(),
            text,
            owners,
        })
    }

    /// The item in its new place, as the file names it.
    pub(super) fn new_path(&self, source: &Source) -> String {
        format!("{}::{}", source.to, self.name)
    }

    /// The module that `path` in `source` leads to.
    fn module_at<'s>(
        &self,
        sources: &'s [Source],
        source: &Source,
        path: &scopes::Path,
    ) -> Option<Place<'s>> {
        sources.iter().find_map(|other| {
            let called = self.graph.caller_spelling(&source.owners, &other.owners);
            let called = called.ok()?;
            let of_file = other.owners[0].module.segments.len();
            let scope = other.scopes.iter().find(|scope| {
                let below = scope.module[of_file..].iter().map(String::as_str);
                let whole: Vec<&str> = [called.as_str()].into_iter().chain(below).collect();
                path.is(&whole.join("::"))
            });
            Some((other, scope?))
        })
    }

    /// Whether the module has another item of the name, or the item itself, in every build that has a
    /// star under the conditions `of_star`.
    pub(super) fn taken(
        &self,
        sources: &[Source],
        (source, scope): Place,
        of_star: &[&String],
    ) -> Taken {
        let sure = |attributes: &[String]| {
            let is_always = conditions(attributes).all(|it| of_star.contains(&it));
            if is_always {
                Taken::Surely
            } else {
                Taken::Perhaps
            }
        };
        let items = scope.items.iter().filter(|it| it.name == self.name);
        let items = items.filter(|it| it.kinds & self.kinds != 0);
        let mut found: Vec<Taken> = items.map(|it| sure(&it.attributes)).collect();
        let uses = scope.uses.iter().filter(|it| {
            it.local.as_deref() == Some(self.name) && !it.path.is(&self.new_path(source))
        });
        found.extend(
            uses.map(|it| match self.kinds_of(sources, source, &it.path) {
                Some(kinds) if kinds & self.kinds == 0 => Taken::No,
                // `pub use shop_derive::Take;` can be the derive for the trait.
                None if self.kinds & TYPE != 0 => Taken::Perhaps,
                _ => sure(&it.attributes),
            }),
        );
        match () {
            () if found.contains(&Taken::Surely) => Taken::Surely,
            () if found.contains(&Taken::Perhaps) => Taken::Perhaps,
            () => Taken::No,
        }
    }

    /// The kinds of names that `path` in `source` brings, when that is an item of a module here.
    fn kinds_of(&self, sources: &[Source], source: &Source, path: &scopes::Path) -> Option<u8> {
        let (_, name) = path.own.as_deref()?.rsplit_once("::")?;
        let (_, scope) = self.module_at(sources, source, &path.parent())?;
        let items = scope.items.iter().filter(|it| it.name == name);
        items.map(|it| it.kinds).reduce(|one, other| one | other)
    }

    /// Whether `path` in `source` is the module that the item leaves, also by a name that an import
    /// gives it: `models::*` beside `pub use inner::models;`.
    pub(super) fn leads_to_old(
        &self,
        sources: &[Source],
        source: &Source,
        path: &scopes::Path,
        depth: usize,
    ) -> bool {
        if path.is(&source.from) {
            return true;
        }
        let Some(own) = path.own.as_deref().filter(|_| depth < 5) else {
            return false;
        };
        let ends = own.match_indices("::").map(|(at, _)| at).skip(1);
        ends.chain([own.len()]).any(|end| {
            let Some((module, name)) = own[..end].rsplit_once("::") else {
                return false;
            };
            let module = scopes::Path {
                own: Some(module.to_string()),
                other: None,
            };
            let Some((other, scope)) = self.module_at(sources, source, &module) else {
                return false;
            };
            let mut uses = scope.uses.iter();
            uses.any(|it| {
                it.local.as_deref() == Some(name)
                    && self.leads_to_old(sources, other, &it.path.with(&own[end..]), depth + 1)
            })
        })
    }

    /// Whether another file is this module in other builds: `#[path = "unix.rs"] mod imp;`.
    pub(super) fn has_twin(&self) -> bool {
        let old = &self.from[0];
        self.graph
            .nodes
            .iter()
            .any(|it| it.identity == old.identity && it.module == old.module && it.file != old.file)
    }

    /// Whether the module had an import of the item that others could not use, at least under these
    /// `conditions`. That hides what a star brings, so that nobody had it from there.
    pub(super) fn was_hidden(&self, (source, scope): Place, conditions: &[&String]) -> bool {
        let text = std::fs::read_to_string(&source.file).unwrap_or_default();
        let owner = &source.owners[0];
        let edition = rust_syntax::edition(&owner.root);
        let before = scopes(&text, &owner.module.segments, edition);
        let before = before.iter().filter(|it| it.module == scope.module);
        before.flat_map(|it| &it.uses).any(|it| {
            let mut own = self::conditions(&it.attributes);
            it.local.as_deref() == Some(self.name)
                && !is_public(it)
                && own.all(|it| conditions.contains(&it))
        })
    }

    /// Whether the module shows the item from its new place already, at least under these
    /// `conditions`.
    pub(super) fn shows<'s>(
        &self,
        sources: &'s [Source],
        (source, scope): Place<'s>,
        conditions: &[&String],
        seen: &mut Vec<*const Scope>,
    ) -> bool {
        if seen.contains(&(scope as *const Scope)) {
            return false;
        }
        seen.push(scope);
        let uses = scope.uses.iter().filter(|it| {
            let mut own = self::conditions(&it.attributes);
            is_public(it) && own.all(|it| conditions.contains(&it))
        });
        uses.into_iter().any(|it| match &it.local {
            Some(local) => local == self.name && it.path.is(&self.new_path(source)),
            None if it.path.is(&source.to) => true,
            None => {
                let next = self.module_at(sources, source, &it.path);
                next.is_some_and(|it| self.shows(sources, it, conditions, seen))
            }
        })
    }

    /// Whether the path to the name at `at` in `source` leads to the item after the move too.
    pub fn keeps(&self, sources: &[Source], source: &Source, at: usize) -> Option<Kept> {
        let edition = rust_syntax::edition(&source.owners[0].root);
        let module = &source.owners[0].module.segments;
        let (path, within) = scopes::path_before(&source.text, at, module, edition)?;
        if path.is(&source.from) {
            let is_hidden = !self.can_name(source, &within) && self.old(sources).is_some();
            return is_hidden.then_some(Kept::ByOld);
        }
        let place = self.module_at(sources, source, &path)?;
        let is_shown = self.hands_on(sources, place, &mut Vec::new());
        is_shown.then_some(Kept::ByOther)
    }

    /// The module that the item leaves, when it can show the item to others.
    pub(super) fn old<'s>(&self, sources: &'s [Source]) -> Option<&'s Source> {
        let old = &self.from[0];
        let mut sources = sources.iter().filter(|_| old.scope.start == 0);
        sources.find(|it| it.file == old.file && self.can_name(it, &old.module.segments))
    }

    /// Whether the module has the item by an import, or shows it to every crate by a star.
    fn hands_on<'s>(
        &self,
        sources: &'s [Source],
        (source, scope): Place<'s>,
        seen: &mut Vec<*const Scope>,
    ) -> bool {
        if seen.contains(&(scope as *const Scope)) {
            return false;
        }
        seen.push(scope);
        let old = format!("{}::{}", source.from, self.name);
        scope.uses.iter().any(|it| match &it.local {
            Some(local) if local != self.name => false,
            Some(_) if it.path.is(&old) => true,
            // Such a star gets no line.
            None if !is_public(it) || self.visibility != "pub" => false,
            None if it.path.is(&source.from) => true,
            local => {
                let module = match local {
                    Some(_) => it.path.parent(),
                    None => it.path.clone(),
                };
                let next = self.module_at(sources, source, &module);
                next.is_some_and(|it| self.hands_on(sources, it, seen))
            }
        })
    }

    /// Whether code in `module` of the crate of `source` can name the module that gets the item.
    pub(super) fn can_name(&self, source: &Source, module: &[String]) -> bool {
        let to = &self.to[0];
        let path = &to.module.segments;
        let is_own = source.to.starts_with("crate");
        (1..=path.len()).all(|len| {
            let mut nodes = self.graph.nodes.iter();
            let node = nodes
                .find(|it| it.identity == to.identity && it.module.segments == path[..len])
                .and_then(|it| it.declaration.as_ref());
            // One that the move declares can be named.
            let Some((file, declaration)) = node else {
                return true;
            };
            let text = std::fs::read_to_string(file).unwrap_or_default();
            let edition = rust_syntax::edition(&to.root);
            let shown = module_visibility(&text, declaration.span.start, edition);
            match shown.as_deref() {
                Some("pub") => true,
                _ if !is_own => false,
                None | Some("pub(self)") => module.starts_with(&path[..len - 1]),
                Some("pub(super)") => module.starts_with(&path[..len.saturating_sub(2)]),
                Some(_) => true,
            }
        })
    }
}
