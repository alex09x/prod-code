/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! Names the new module where a file names the old one for the item, `b.take` for `a.take`.

use std::path::Path;

use super::files::{folder, is_package, module_path, split_dots};
use super::follow::Route;
use super::members::{Member, members};
use super::module::{Entry, Import, Module, Place};
use super::place::put_beside;
use super::read::{Source, all, names, span};
use super::taking::{put_behind, take_entries};
use super::view::View;
use crate::move_polyglot::edits::Edits;

/// Whether nothing in the file is called `name`, so that an import can be.
fn is_free(source: &Source, module: &Module, name: &str) -> bool {
    let mut locals = module.imports.iter().flat_map(|it| &it.entries);
    !names(source, source.root).contains(name) && !locals.any(|it| it.local == name)
}

/// What a file calls the new module, and the import that it needs for that.
struct Renamed {
    /// `b`, or `shop.b`. Nothing when the item is called by its name alone.
    object: String,
    added: Option<Added>,
}

enum Added {
    /// In the list of the import that brings the old module.
    Entry(String),
    Line(String),
}

/// How the file goes on using the new module as it did the old one, which an entry of an import
/// brings. `None` when the name for it is taken.
fn renamed(
    source: &Source,
    (view, file, module): (&View, &Path, &Module),
    route: &Route,
    (import, entry): (&Import, &Entry),
) -> Option<Renamed> {
    let (files, new) = (route.files, module_path(route.new));
    let is_dotted = |import: &Import, entry: &Entry| import.module.is_none() && !entry.has_alias;
    let same_place = |it: &&Import| it.place == import.place || it.place == Place::Top;
    let mut near = module.imports.iter().filter(same_place);
    let there = near.find_map(|it| {
        it.entries
            .iter()
            .find_map(|entry| match is_dotted(it, entry) {
                true => {
                    let found = files.find(file, &entry.name)?;
                    (found.path() == new).then(|| entry.name.clone())
                }
                false => {
                    let path = view.module_of(file, it, entry)?;
                    (path == new).then(|| entry.local.clone())
                }
            })
    });
    if let Some(object) = there {
        return Some(Renamed {
            object,
            added: None,
        });
    }
    if is_dotted(import, entry) {
        let name = files.named_like(file, &new, (file, &entry.name));
        let first = name.split('.').next()?;
        let is_same = first == entry.local && entry.name.contains('.');
        return (is_same || is_free(source, module, first)).then(|| Renamed {
            object: name.clone(),
            added: Some(Added::Entry(name)),
        });
    }
    let name = new.file_name()?.to_string_lossy().into_owned();
    if !is_free(source, module, &name) {
        return None;
    }
    let package = folder(&new);
    let from = files.find(file, &import.written).map(|it| it.path());
    let added = if import.module.is_some() && from.as_deref() == Some(package) {
        Added::Entry(name.clone())
    } else {
        let like = match import.module {
            Some(_) => &import.written,
            None => &entry.name,
        };
        let (dots, absolute) = split_dots(like);
        let start = files.start_of(file, absolute);
        let parent = match dots {
            0 => start.as_ref().and_then(|it| files.name_from(it, package)),
            _ => files.relative(file, package, &files.proven_by(file, like)),
        };
        match parent {
            Some(parent) => Added::Line(format!("from {parent} import {name}")),
            None if start.as_deref() == Some(package) => Added::Line(format!("import {name}")),
            None => return None,
        }
    };
    Some(Renamed {
        object: name,
        added: Some(added),
    })
}

/// How an entry that is a module could be written as one: `shop.a` for `from shop import a`.
fn written_as(import: &Import, entry: &Entry) -> String {
    match import.written.as_str() {
        "" => entry.name.clone(),
        written if written.ends_with('.') => format!("{written}{}", entry.name),
        written => format!("{written}.{}", entry.name),
    }
}

/// Writes `b.take` in place of each `a.take`, or `take` where `b` is taken. The new module itself
/// (`is_new`) has the item as `take`, and needs no import.
pub(super) fn name_members(
    source: &Source,
    (view, file, module): (&View, &Path, &Module),
    route: &Route,
    is_new: bool,
    edits: &mut Edits,
) -> Vec<String> {
    let name = &route.item.name;
    let mut members = members(source, (view, file, module), (route.old, name));
    // What a test puts in its place there is still used there.
    members.retain(|it| !(it.is_by_text && route.is_kept));
    let is_bare = is_free(source, module, name);
    let mut notes = Vec::new();
    let mut imports: Vec<(usize, usize)> = members.iter().map(|it| (it.import, it.entry)).collect();
    imports.sort_unstable();
    imports.dedup();
    for (index, at) in imports {
        let import = &module.imports[index];
        let entry = &import.entries[at];
        // `from . import fast as impl` in one branch and `slow as impl` in the other.
        let paths = module.import_of(&entry.local).into_iter();
        let paths = paths.filter(|(it, _)| matches!(it.place, Place::Guarded(_)));
        let mut paths = paths.filter_map(|(it, entry)| view.module_of(file, it, entry));
        if paths.any(|it| it != module_path(route.old)) {
            continue;
        }
        let bare = || {
            let like = written_as(import, entry);
            let new = module_path(route.new);
            let path = route.files.named_like(file, &new, (file, &like));
            let line = Added::Line(format!("from {path} import {name}"));
            is_bare.then(|| Renamed {
                object: String::new(),
                added: (!is_new).then_some(line),
            })
        };
        let named = || renamed(source, (view, file, module), route, (import, entry));
        let found = if is_new {
            bare()
        } else {
            named().or_else(bare)
        };
        let Some(Renamed { object, added }) = found else {
            continue;
        };
        let own: Vec<&Member> = members
            .iter()
            .filter(|it| (it.import, it.entry) == (index, at))
            .collect();
        // `take = 1` is a variable of its own.
        if object.is_empty() && own.iter().any(|it| it.is_by_text || it.is_target) {
            continue;
        }
        for member in &own {
            let text = match object.as_str() {
                "" => name.clone(),
                object if member.is_by_text => object.to_string(),
                object => format!("{object}.{name}"),
            };
            edits.replace(member.span.clone(), text);
        }
        let nodes = all(source.root).into_iter();
        let same =
            nodes.filter(|it| it.kind() == "identifier" && source.text[span(*it)] == *entry.local);
        let same = same.filter(|it| !import.span.contains(&it.start_byte()));
        let mut quoted = module.uses.iter().filter(|it| it.is_quoted);
        let is_spare = same.count() == own.len()
            && !is_package(file)
            && !quoted.any(|it| it.name == entry.local);
        let is_only = import.entries.len() == 1;
        match added {
            Some(Added::Entry(it)) => {
                notes.push(format!("{it}.{name}"));
                match is_spare {
                    true => edits.replace(entry.span.clone(), it),
                    false if import.module.is_none() => {
                        put_behind(source, import, (&format!("import {it}"), ""), edits);
                    }
                    false => put_beside(source.text, import, (&it, ""), edits),
                }
            }
            Some(Added::Line(line)) => {
                notes.push(line.clone());
                if is_spare && is_only {
                    edits.replace(import.span.clone(), line);
                    continue;
                }
                put_behind(source, import, (&line, ""), edits);
                if is_spare {
                    take_entries(source, import, |it| it == at, edits);
                }
            }
            None if is_spare => take_entries(source, import, |it| it == at, edits),
            None => {}
        }
    }
    notes
}
