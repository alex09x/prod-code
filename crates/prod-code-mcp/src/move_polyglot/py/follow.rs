/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The files that have an item from its old module, and the new one, which can be such a file too.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Result, bail};

use super::files::{Files, module_path};
use super::item::Item;
use super::members::{end_of_old, names_item};
use super::module::{Entry, Import};
use super::place::put_beside;
use super::read::read;
use super::renamed::name_members;
use super::taking::{put_behind, take_entries};
use super::view::View;
use crate::move_polyglot::edits::{Edits, tidy};
use crate::move_polyglot::entries::remark;

pub(super) struct Route<'r> {
    pub item: &'r Item,
    pub old: &'r Path,
    pub new: &'r Path,
    pub files: &'r Files,
    /// The old module uses the item, and goes on having it by an import.
    pub is_kept: bool,
    /// The names that only the item has from an import of the old module: what a test puts in their
    /// place has to be in that of the new one.
    pub follows: BTreeSet<String>,
}

/// `text` of `file` with its imports of the item from the new module, and what has changed. `None`
/// when it has none.
pub(super) fn follow(
    text: &str,
    file: &Path,
    route: &Route,
    view: &View,
) -> Option<(String, Vec<String>)> {
    let (item, files) = (route.item, route.files);
    let (edits, notes) = read(text, |source| {
        let module = view.module(file);
        let (mut edits, mut notes) = (Edits::default(), Vec::new());
        let from_old = module.imports.iter().filter(|it| {
            it.module.is_some() && files.file(file, &it.written).as_deref() == Some(route.old)
        });
        for import in from_old {
            let moved = import.entries.iter().filter(|it| it.name == item.name);
            let remark = moved.clone().map(|it| remark(text, &it.span));
            let remark = remark.max_by_key(|it| it.len()).unwrap_or_default();
            let moved: Vec<&str> = moved.map(|it| &text[it.span.clone()]).collect();
            if moved.is_empty() {
                continue;
            }
            let like = (file, import.written.as_str());
            let path = files.named_like(file, &module_path(route.new), like);
            notes.push(format!("from {path} import {}", item.name));
            if moved.len() == import.entries.len() {
                edits.replace(import.module.clone().unwrap_or_default(), path);
                continue;
            }
            take_entries(
                source,
                import,
                |it| import.entries[it].name == item.name,
                &mut edits,
            );
            let moved = moved.join(", ");
            let block = |it: &Import| {
                let node = source
                    .root
                    .descendant_for_byte_range(it.span.start, it.span.end);
                node.and_then(|it| it.parent()).map(|it| it.id())
            };
            let mut beside = module.imports.iter().filter(|it| {
                let is_new = files.file(file, &it.written).as_deref() == Some(route.new);
                it.module.is_some()
                    && is_new
                    && !it.entries.is_empty()
                    && block(it) == block(import)
            });
            match beside.next() {
                Some(other) => put_beside(text, other, (&moved, remark), &mut edits),
                None => {
                    let line = format!("from {path} import {moved}");
                    put_behind(source, import, (&line, remark), &mut edits);
                }
            }
        }
        let named = name_members(source, (view, file, &module), route, false, &mut edits);
        notes.extend(named);
        for it in module.texts.iter().filter(|_| !route.is_kept) {
            let end = end_of_old(files, route.old, file, &it.text);
            let is_named = |end: &usize| {
                let mut needs = route.follows.iter();
                let rest = &it.text[*end..];
                names_item(rest, &item.name) || needs.any(|it| names_item(rest, it))
            };
            let Some(end) = end.filter(is_named) else {
                continue;
            };
            let start = files.start_of(file, &it.text[..end]);
            let path = start.and_then(|it| files.name_from(&it, &module_path(route.new)));
            if let Some(path) = path.filter(|_| it.is_path) {
                notes.push(format!("\"{path}{}\"", &it.text[end..]));
                edits.replace(it.at..it.at + end, path);
            }
        }
        (edits, notes)
    });
    (!edits.is_empty()).then(|| (edits.apply(text), notes))
}

/// `text` of the new module without its imports of the item, which it has itself now.
pub(super) fn forget(text: &str, route: &Route, view: &View, called: &str) -> Result<String> {
    let (item, file) = (route.item, route.new);
    let (edits, other) = read(text, |source| {
        let module = view.module(file);
        let (mut edits, mut other) = (Edits::default(), None);
        for import in module.imports.iter().filter(|it| it.module.is_some()) {
            if route.files.file(file, &import.written).as_deref() != Some(route.old) {
                continue;
            }
            let is_it = |it: &Entry| it.name == item.name;
            let mut names = import.entries.iter().filter(|it| is_it(it));
            other = other.or(names
                .find(|it| it.local != item.name)
                .map(|it| it.local.clone()));
            if import.entries.iter().any(is_it) {
                take_entries(source, import, |it| is_it(&import.entries[it]), &mut edits);
            }
        }
        name_members(source, (view, file, &module), route, true, &mut edits);
        (edits, other)
    });
    if let Some(other) = other {
        bail!(
            "{called} calls `{}` by the name `{other}`. Give it one name first",
            item.name
        );
    }
    Ok(tidy(text, edits.apply(text)))
}

/// `text` of `file` with a line for the item behind the star that brought it.
pub(super) fn show_again(
    text: &str,
    file: &Path,
    route: &Route,
    star: &Import,
) -> (String, String) {
    let path = module_path(route.new);
    let path = route.files.named_like(file, &path, (file, &star.written));
    let line = format!("from {path} import {}", route.item.name);
    let mut edits = Edits::default();
    read(text, |source| {
        put_behind(source, star, (&line, ""), &mut edits)
    });
    (edits.apply(text), line)
}
