/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Moves in Python. They go by the syntax tree, and what Python does when it loads the files is
//! played through before anything is written: nobody else tells that an import comes too early.

mod bound;
mod code;
mod files;
mod follow;
mod item;
mod known;
mod linked;
mod lists;
mod loading;
mod meaning;
mod members;
mod module;
mod naming;
mod new_file;
mod notes;
mod origin;
mod origins;
mod place;
mod plan;
mod read;
mod renamed;
mod rewrite;
mod scope;
mod sources;
mod stars;
mod steps;
mod taking;
mod ties;
mod types;
mod view;

#[cfg(test)]
mod tests;

pub(super) use plan::plan;

/// Whether the name at `at` in `text` is that of something at the top of the file.
pub(crate) fn is_at_top(text: &str, at: usize) -> bool {
    read::read(text, |source| {
        let names = bound::bound(source, source.root).names.into_iter();
        let mut places = names.flat_map(|(name, places)| {
            places
                .into_iter()
                .map(move |place| place..place + name.len())
        });
        places.any(|it| it.contains(&at))
    })
}

use std::path::Path;

/// The name by which others import the module in `file`: `shop.a` for `src/shop/a.py`.
pub(super) fn module_name(file: &Path, root: &Path) -> String {
    let above = file.ancestors().skip(1).map(|it| it.join("__init__.py"));
    let packages = above.filter(|it| it.is_file());
    let files = files::Files::new(root, packages.chain([file.to_path_buf()]));
    files.name(&files::module_path(file))
}

/// Whether the project of `file` has its own settings for the type checker.
pub(super) fn has_settings(file: &Path, root: &Path) -> bool {
    let folders = file
        .ancestors()
        .skip(1)
        .take_while(|it| it.starts_with(root));
    folders.into_iter().any(|folder| {
        let project = std::fs::read_to_string(folder.join("pyproject.toml")).unwrap_or_default();
        folder.join("pyrightconfig.json").is_file()
            || ["[tool.pyright", "[tool.basedpyright"]
                .iter()
                .any(|it| project.contains(it))
    })
}

/// `text` with `from <module> import <entry>` among the imports at its top.
pub(super) fn with_import(text: &str, module: &str, entry: &str) -> String {
    let wanted = place::Wanted {
        module: Some(module),
        entry,
        is_type: false,
        behind: "",
    };
    place::with_import(text, &wanted, &|_| false)
}
