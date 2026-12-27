/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Which file an import in Python leads to, and how an import names a file.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use super::known::is_standard;
use super::sources::is_module;

/// What a name of a module is.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Found {
    File(PathBuf),
    /// A folder without an `__init__.py`.
    Folder(PathBuf),
}

impl Found {
    /// The path of the module, which has no extension.
    pub fn path(&self) -> PathBuf {
        match self {
            Found::File(file) => module_path(file),
            Found::Folder(folder) => folder.clone(),
        }
    }

    pub fn file(&self) -> Option<&Path> {
        match self {
            Found::File(file) => Some(file),
            Found::Folder(_) => None,
        }
    }
}

/// The Python files of a checkout.
pub(super) struct Files {
    root: PathBuf,
    files: BTreeSet<PathBuf>,
    /// The paths of the modules and packages, by their last name.
    modules: BTreeMap<String, BTreeSet<PathBuf>>,
    /// Where the absolute names in the imports of files start, as far as these tell.
    chosen: RefCell<HashMap<(PathBuf, String), Option<PathBuf>>>,
    /// The folders in which such names start.
    shown: RefCell<BTreeSet<PathBuf>>,
}

/// The path of the module in `file` without an extension: the folder for an `__init__.py`.
pub(super) fn module_path(file: &Path) -> PathBuf {
    match file.file_stem() {
        Some(stem) if stem == "__init__" => folder(file).to_path_buf(),
        _ => file.with_extension(""),
    }
}

pub(super) fn is_package(file: &Path) -> bool {
    file.file_stem().is_some_and(|it| it == "__init__")
}

pub(super) fn folder(file: &Path) -> &Path {
    file.parent().unwrap_or(Path::new(""))
}

fn dotted(path: &Path) -> String {
    let parts: Vec<_> = path.iter().map(|part| part.to_string_lossy()).collect();
    parts.join(".")
}

/// Whether an import can name `path`: `my-tools/a.py` has no name.
fn has_name(path: &Path) -> bool {
    path.iter().all(|part| {
        let part = part.to_string_lossy();
        let is_letter = |c: char| c.is_alphanumeric() || c == '_';
        part.chars().all(is_letter) && !part.starts_with(|c: char| c.is_ascii_digit())
    })
}

/// How many dots `written` starts with, and the name behind them.
pub(super) fn split_dots(written: &str) -> (usize, &str) {
    let name = written.trim_start_matches('.');
    (written.len() - name.len(), name)
}

fn path_of(name: &str) -> PathBuf {
    name.split('.').filter(|part| !part.is_empty()).collect()
}

impl Files {
    pub fn new(root: &Path, files: impl IntoIterator<Item = PathBuf>) -> Self {
        let files: BTreeSet<PathBuf> = files.into_iter().collect();
        let mut modules: BTreeMap<String, BTreeSet<PathBuf>> = BTreeMap::new();
        for file in files.iter().filter(|it| is_module(it)) {
            let path = module_path(file);
            let below = path
                .ancestors()
                .take_while(|it| *it != root && it.starts_with(root));
            for path in below {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let is_new = modules
                    .entry(name.into_owned())
                    .or_default()
                    .insert(path.into());
                if !is_new {
                    break;
                }
            }
        }
        Self {
            root: root.to_path_buf(),
            files,
            modules,
            chosen: RefCell::default(),
            shown: RefCell::default(),
        }
    }

    pub fn has(&self, file: &Path) -> bool {
        self.files.contains(file)
    }

    /// Whether the checkout has the module called `name`, wherever it starts.
    pub fn is_own(&self, name: &str) -> bool {
        let first = name.split('.').next().unwrap_or(name);
        self.modules.contains_key(first)
    }

    pub fn is_package(&self, folder: &Path) -> bool {
        ["__init__.py", "__init__.pyi"]
            .iter()
            .any(|it| self.has(&folder.join(it)))
    }

    /// The module at `path`, which has no extension.
    pub fn at(&self, path: &Path) -> Option<Found> {
        let beside = |ending: &str| {
            let name = path.file_name()?.to_string_lossy();
            Some(path.with_file_name(format!("{name}{ending}")))
        };
        let files = [
            Some(path.join("__init__.py")),
            beside(".py"),
            Some(path.join("__init__.pyi")),
            beside(".pyi"),
        ];
        let file = files.into_iter().flatten().find(|it| self.has(it));
        file.map(Found::File).or_else(|| {
            let mut behind = self.files.range(path.join("")..);
            let is_folder = behind.next().is_some_and(|it| it.starts_with(path));
            is_folder.then(|| Found::Folder(path.to_path_buf()))
        })
    }

    /// The module that `written` in an import of `from` is, when the checkout has it.
    pub fn find(&self, from: &Path, written: &str) -> Option<Found> {
        let (dots, name) = split_dots(written);
        let start = match dots {
            0 => self.start_of(from, name)?,
            up => folder(from).ancestors().nth(up - 1)?.to_path_buf(),
        };
        self.at(&start.join(path_of(name)))
    }

    /// The path that a relative `written` in `from` means, whether something is there or not.
    pub fn relative_path(&self, from: &Path, written: &str) -> Option<PathBuf> {
        let (dots, name) = split_dots(written);
        let start = folder(from).ancestors().nth(dots.checked_sub(1)?)?;
        Some(start.join(path_of(name)))
    }

    /// Whether git ignores the module at `path`: `_version.py`, which a build makes.
    pub fn is_ignored(&self, path: &Path) -> bool {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let file = path.with_file_name(format!("{name}.py"));
        file.is_file() || path.join("__init__.py").is_file()
    }

    /// The file that it is.
    pub fn file(&self, from: &Path, written: &str) -> Option<PathBuf> {
        self.find(from, written)?.file().map(Path::to_path_buf)
    }

    /// Whether names usually start in `folder`: the checkout itself, or its `src`.
    pub fn is_usual(&self, folder: &Path) -> bool {
        folder == self.root || folder == self.root.join("src")
    }

    /// The folder in which the absolute `name` starts for `from`: one that Python searches.
    pub fn start_of(&self, from: &Path, name: &str) -> Option<PathBuf> {
        let key = (from.to_path_buf(), name.to_string());
        if let Some(chosen) = self.chosen.borrow().get(&key) {
            return chosen.clone();
        }
        let (starts, is_sure) = self.starts_of(from, name);
        starts.into_iter().next().filter(|_| is_sure)
    }

    /// Says where `name` starts for `from`, as what it imports tells. `None` is for a package that is
    /// installed.
    pub fn choose(&self, from: &Path, name: &str, start: Option<PathBuf>) {
        self.shown.borrow_mut().extend(start.clone());
        let mut chosen = self.chosen.borrow_mut();
        chosen.insert((from.to_path_buf(), name.to_string()), start);
    }

    /// The folders in which `name` can start for `from`, the best guess first, and whether that is
    /// more than a guess.
    pub fn starts_of(&self, from: &Path, name: &str) -> (Vec<PathBuf>, bool) {
        let path = path_of(name);
        let last = name.rsplit('.').next().unwrap_or(name);
        let same = self.modules.get(last).into_iter().flatten();
        let starts = same
            .filter(|it| it.ends_with(&path))
            .filter_map(|it| it.ancestors().nth(path.iter().count()))
            .filter(|it| it.starts_with(&self.root));
        // `from celery import Celery` in `shop/celery.py` is of the package that is installed.
        let own = (!is_package(from)).then(|| module_path(from));
        let starts = starts.filter(|it| own.as_ref() != Some(&it.join(&path)));
        let beside = folder(from);
        let is_usual = |it: &Path| self.is_usual(it);
        let starts = starts.filter(|it| match self.is_package(it) {
            // A folder that Python searches can be a package all the same, as with an `__init__.py`
            // in `src` or beside the scripts.
            true => {
                let is_src = it.file_name().is_some_and(|it| it == "src" || it == "lib");
                !is_standard(name) && (*it == beside || is_usual(it) || is_src)
            }
            // What comes with Python is found first, but for the folder of a script.
            false => !is_standard(name) || *it == beside || is_usual(it),
        });
        let mut starts: Vec<&Path> = starts.collect();
        // A plain folder counts only when nothing else has the name.
        let first = path.iter().next().unwrap_or_default().to_os_string();
        let is_real = |it: &&Path| {
            let first = it.join(&first);
            self.is_package(&first) || self.has(&first.with_extension("py"))
        };
        if starts.iter().any(is_real) {
            starts.retain(is_real);
        }
        // The nearest one above the file wins: two programs can each have their own `utils`.
        let shared = |it: &Path| {
            let parts = it.components().zip(from.components());
            parts.take_while(|(one, other)| one == other).count()
        };
        let rank = |it: &&Path| {
            let is_above = from.starts_with(it);
            (!is_above, self.is_package(it), usize::MAX - shared(it))
        };
        starts.sort_by_key(rank);
        let is_sure = match starts.as_slice() {
            [first, second, ..] => {
                from.starts_with(first) || is_usual(first) || rank(first) < rank(second)
            }
            _ => true,
        };
        (starts.into_iter().map(Path::to_path_buf).collect(), is_sure)
    }

    /// The absolute name of the module at `path`, which starts in the folder `start`.
    pub fn name_from(&self, start: &Path, path: &Path) -> Option<String> {
        let below = path.strip_prefix(start).ok().filter(|it| has_name(it))?;
        (!below.as_os_str().is_empty()).then(|| dotted(below))
    }

    /// The same without a hint: it starts where other imports show it, else in `src`, else beside the
    /// outermost package, else in the checkout.
    pub fn name(&self, path: &Path) -> String {
        let folders = || path.ancestors().skip(1);
        let shown = self.shown.borrow();
        let shown = folders().find(|it| shown.contains(*it));
        let src = folders().find(|it| it.file_name().is_some_and(|it| it == "src"));
        let src = src.filter(|it| it.starts_with(&self.root) && *it != self.root);
        let is_in_package = self.is_package(path) || self.is_package(folder(path));
        let mut outside = folders().filter(|it| !self.is_package(it));
        let outside = outside.next().filter(|_| is_in_package);
        let start = shown.or(src).or(outside).unwrap_or(&self.root);
        // Else as far up as every folder has a name for Python.
        let above = folders().take_while(|it| path.strip_prefix(it).is_ok_and(has_name));
        let name = self.name_from(start, path);
        let name = name.or_else(|| self.name_from(above.last()?, path));
        name.unwrap_or_else(|| dotted(path))
    }

    /// Whether several folders could be where the name of the module at `path` starts, and no import
    /// shows which: `src/services/api/app/a.py` with a package `app`.
    pub fn is_open(&self, path: &Path) -> bool {
        let folders = || path.ancestors().skip(1);
        let shown = self.shown.borrow();
        let src = folders().find(|it| it.file_name().is_some_and(|it| it == "src"));
        let src = src.filter(|it| it.starts_with(&self.root) && *it != self.root);
        let outside = folders().find(|it| !self.is_package(it));
        let is_in_package = self.is_package(folder(path));
        is_in_package && src.is_some() && src != outside && !folders().any(|it| shown.contains(it))
    }

    /// The name of the module at `path` from the package of `from`: `.b`, or `..util.b`. The folders
    /// in `proven` are packages without an `__init__.py`.
    pub fn relative(&self, from: &Path, path: &Path, proven: &[PathBuf]) -> Option<String> {
        let mut packages = folder(from).ancestors().enumerate();
        let (up, package) = packages.find(|(_, it)| path.starts_with(it))?;
        let is_package = self.is_package(package) || proven.iter().any(|it| it == package);
        let below = path.strip_prefix(package).ok().filter(|it| has_name(it))?;
        let is_inside = is_package && package.starts_with(&self.root);
        is_inside.then(|| ".".repeat(up + 1) + &dotted(below))
    }

    /// The folders that the dots of `like` in an import of `file` show to be packages.
    pub fn proven_by(&self, file: &Path, like: &str) -> Vec<PathBuf> {
        let folders = folder(file).ancestors().take(split_dots(like).0);
        folders.map(Path::to_path_buf).collect()
    }

    /// What `from` calls the module at `path`, in the way in which `like` names another one in
    /// `file`.
    pub fn named_like(&self, from: &Path, path: &Path, (file, like): (&Path, &str)) -> String {
        let (dots, name) = split_dots(like);
        let found = match dots {
            0 => {
                let start = self.start_of(file, name);
                start.and_then(|it| self.name_from(&it, path))
            }
            _ => self.relative(from, path, &self.proven_by(file, like)),
        };
        found.unwrap_or_else(|| self.name(path))
    }
}

#[cfg(test)]
#[path = "tests/files.rs"]
mod tests;
