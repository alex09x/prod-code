/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What the files of a project call a module.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::files::{folder, module_path, split_dots};
use super::module::{Import, Place};
use super::read::{Source, field, read, statements};
use super::rewrite::Planner;
use super::steps::is_for_main;
use super::view::View;

/// The most files that are read for the way in which a project names its modules.
const MAX_READ: usize = 200;

impl Planner<'_> {
    /// What `from` calls the module at `path`, in the way that is usual there.
    pub fn path_from(&self, from: &Path, path: &Path, around: &[PathBuf]) -> String {
        let files = self.route.files;
        let own = self.names_in(from);
        if let Some(like) = own.first() {
            return files.named_like(from, path, (from, like));
        }
        // Whoever imports one of the two shows where their names start, and so do the files beside.
        let two = [self.route.old, self.route.new];
        let beside = self.scripts.iter().filter(|it| folder(it) == folder(from));
        let around = around.iter().map(PathBuf::as_path).chain(two);
        for file in around.chain(beside.map(PathBuf::as_path)).take(MAX_READ) {
            // What a script in one folder finds beside it, another one does not.
            let is_there = |start: &PathBuf| {
                from.starts_with(start) || folder(file) == folder(from) || files.is_usual(start)
            };
            for like in self.names_in(file) {
                let name = match split_dots(&like).0 {
                    0 => files
                        .start_of(file, &like)
                        .filter(is_there)
                        .and_then(|it| files.name_from(&it, path)),
                    _ if folder(file) == folder(from) => {
                        files.relative(from, path, &files.proven_by(file, &like))
                    }
                    _ => None,
                };
                if let Some(name) = name {
                    return name;
                }
            }
        }
        if let Some(near) = files
            .relative(from, path, &[])
            .filter(|_| files.is_open(path))
        {
            return near;
        }
        // Python finds what is beside a script and below it, and pytest what is beside a test.
        let is_in_package = files.has(&folder(from).join("__init__.py"));
        let below = files.name_from(folder(from), path);
        below
            .filter(|_| !is_in_package)
            .unwrap_or_else(|| files.name(path))
    }

    /// The modules that the changed files import now and that Python finds, as other files beside
    /// them have some from the same folder. The type checker can know less of where Python looks.
    pub fn known(&self, after: &View, texts: &BTreeMap<PathBuf, String>) -> BTreeSet<String> {
        let files = self.route.files;
        let starts = |file: &Path| {
            let names = self.names_in(file).into_iter();
            let names = names.filter(|it| split_dots(it).0 == 0);
            names
                .filter_map(|it| files.start_of(file, &it))
                .collect::<Vec<_>>()
        };
        let mut known = BTreeSet::new();
        for file in texts.keys() {
            let was = self.names_in(file);
            let module = after.module(file);
            for name in module.imports.iter().flat_map(modules_of) {
                // It is no new problem of the file that the checker does not find it.
                if was.contains(&name) {
                    known.insert(name);
                    continue;
                }
                // `_version.py`, which a build makes and the node does not have.
                if split_dots(&name).0 > 0 {
                    let path = files.relative_path(file, &name);
                    known.extend(path.filter(|it| files.is_ignored(it)).map(|_| name));
                    continue;
                }
                let Some(start) = files.start_of(file, &name) else {
                    continue;
                };
                let beside = self.scripts.iter().filter(|it| folder(it) == folder(file));
                let mut beside = beside.take(MAX_READ);
                if beside.any(|it| starts(it).contains(&start)) {
                    known.insert(name);
                }
            }
        }
        known
    }

    /// Notes of the programs that import from the checkout for the first time. Python looks beside
    /// the file for `python shop/a.py`, and in the folder where one is for `python -m shop.a`.
    pub fn started(&mut self, after: &View, texts: &BTreeMap<PathBuf, String>) {
        let files = self.route.files;
        for file in texts.keys().filter(|it| files.has(it)) {
            let is_main = file.file_stem().is_some_and(|it| it == "__main__");
            let (was, is) = (
                self.names_at_run(self.before, file),
                self.names_at_run(after, file),
            );
            let Some(name) = is.first().filter(|_| was.is_empty()) else {
                continue;
            };
            if !is_main && !is_program(&after.text(file)) {
                continue;
            }
            let start = files.start_of(file, name);
            let is_beside = start.is_some_and(|it| it == folder(file)) && split_dots(name).0 == 0;
            let path = if is_main { folder(file) } else { file };
            let by_path = format!("python {}", self.called(path));
            let path = if is_main {
                folder(file).into()
            } else {
                module_path(file)
            };
            let by_name = format!("python -m {}", files.name(&path));
            let (finds, other) = match is_beside {
                false => (by_name, by_path),
                // Beside a file at the top both look in the same folder.
                true if is_main && folder(file) != self.root => (by_path, by_name),
                true => continue,
            };
            self.notes.push(format!(
                "{} imports `{name}` now. `{finds}` finds that, and `{other}` does not look there",
                self.called(file)
            ));
        }
    }

    /// The modules of the checkout that `file` imports when it runs.
    fn names_at_run(&self, view: &View, file: &Path) -> Vec<String> {
        let module = view.module(file);
        let imports = module.imports.iter().filter(|it| it.place != Place::Types);
        let known = imports
            .flat_map(modules_of)
            .filter(|it| self.route.files.find(file, it).is_some());
        known.collect()
    }

    /// The modules of the checkout that `file` imports, as it calls them.
    fn names_in(&self, file: &Path) -> Vec<String> {
        let module = self.before.module(file);
        let names = module.imports.iter().flat_map(modules_of);
        let known = names.filter(|it| self.route.files.find(file, it).is_some());
        known.collect()
    }
}

/// Whether one starts it as a program: by its first line, or with `if __name__ == "__main__":`.
fn is_program(text: &str) -> bool {
    let has_block = |source: &Source| {
        let mut body = statements(source.root).into_iter();
        body.any(|it| it.kind() == "if_statement" && is_for_main(source, field(it, "condition")))
    };
    text.starts_with("#!") || read(text, has_block)
}

/// `a.b` and `c` of `import a.b, c`, and `a` of `from a import b`.
fn modules_of(import: &Import) -> Vec<String> {
    match import.module {
        Some(_) => vec![import.written.clone()],
        None => import.entries.iter().map(|it| it.name.clone()).collect(),
    }
}
