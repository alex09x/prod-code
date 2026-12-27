/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! Where the things come from that a file has by its names.

use std::path::Path;

use super::module::{Entry, Import, Place as Scope};
use super::view::View;

/// Where a thing comes from: a file and its name there, or a package that is no part of the checkout.
pub(super) type Place = (String, String);

/// Whether both are the same, by whatever way they were imported.
pub(super) fn is_same(one: &Option<Place>, other: &Option<Place>) -> bool {
    let whole = |(module, name): &Place| {
        let whole = match name.as_str() {
            "" => module.clone(),
            name => format!("{module}.{name}"),
        };
        // `typing` has the names of `collections.abc` too.
        let old = ["typing.", "typing_extensions.", "collections.abc."];
        let name = old.iter().find_map(|it| whole.strip_prefix(it));
        name.map_or(whole.clone(), |it| format!("typing.{it}"))
    };
    match (one, other) {
        (Some(one), Some(other)) => {
            let is_file = |it: &Place| it.0.contains(['/', '\\']);
            one == other || (!is_file(one) && !is_file(other) && whole(one) == whole(other))
        }
        _ => one == other,
    }
}

impl View<'_> {
    /// The file or package in which the thing is that `file` calls `name`, and its name there.
    pub fn origin(&self, file: &Path, name: &str) -> Option<Place> {
        self.origin_in(file, name, 0)
    }

    /// All that `file` can have as `name`: `import json`, and `from . import speed as json` in a `try`
    /// below that.
    pub fn origins(&self, file: &Path, name: &str) -> Vec<Option<Place>> {
        let module = self.module(file);
        let imported = module.import_of(name).into_iter();
        let mut found: Vec<Option<Place>> = Vec::new();
        for (import, entry) in imported {
            let origin = self.origin_by(file, (import, entry), 0);
            if !found.iter().any(|it| is_same(it, &origin)) {
                found.push(origin);
            }
        }
        match found.is_empty() {
            true => vec![self.origin(file, name)],
            false => found,
        }
    }

    fn origin_in(&self, file: &Path, name: &str, depth: usize) -> Option<Place> {
        let here = || Some((file.to_string_lossy().into_owned(), name.to_string()));
        let module = self.module(file);
        let imported = module.import_of(name);
        // Of two that bind it the last one counts.
        let is_later = |star: &Import| {
            let mut imports = imported.iter();
            imports.all(|(it, _)| it.span.start < star.span.start)
        };
        let has_star = !imported.is_empty() && module.imports.iter().any(|it| it.is_star);
        let star = has_star.then(|| self.star_of(file, name)).flatten();
        let imported = match star.is_some_and(|it| is_later(&it)) {
            true => Vec::new(),
            false => imported,
        };
        // In a `try` the first one is what the file wants to have.
        let last = imported.last().map(|(it, _)| it.place);
        let mut group = imported.iter().filter(|(it, _)| match last {
            Some(Scope::Guarded(_)) => Some(it.place) == last,
            _ => true,
        });
        let wanted = match last {
            Some(Scope::Guarded(_)) => group.next(),
            _ => group.next_back(),
        };
        let Some(wanted) = wanted.filter(|_| depth < 20) else {
            if module.own.contains_key(name) {
                return here();
            }
            let star = self.star_of(file, name)?;
            let other = self.files.file(file, &star.written)?;
            return self.origin_in(&other, name, depth + 1);
        };
        self.origin_by(file, *wanted, depth)
    }

    /// The same for what one import brings.
    fn origin_by(
        &self,
        file: &Path,
        (import, entry): (&Import, &Entry),
        depth: usize,
    ) -> Option<Place> {
        if let Some(path) = self.module_of(file, import, entry) {
            return Some((path.to_string_lossy().into_owned(), String::new()));
        }
        if import.module.is_none() {
            // `import a.b` and `import a.c` bind the same `a`.
            let first = entry.name.split('.').next().unwrap_or_default();
            let name = if entry.has_alias { &entry.name } else { first };
            return Some((name.to_string(), String::new()));
        }
        match self.files.file(file, &import.written) {
            Some(other) => {
                let there = self.origin_in(&other, &entry.name, depth + 1);
                there.or_else(|| Some((other.to_string_lossy().into_owned(), entry.name.clone())))
            }
            None => Some((import.written.clone(), entry.name.clone())),
        }
    }
}
