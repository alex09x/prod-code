/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Which file an import leads to, and how an import names a file.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::markup::is_markup;
use super::packages::Packages;
use super::settings::{Settings, are_in};
use crate::move_item::ownership::normalize;
use crate::move_polyglot::specifiers::{extension, relative_import_specifier, without_extension};
use crate::parameter_object::Language;

/// What an import can leave out at the end of a path, in the order in which it is tried. A script
/// comes before the types that somebody wrote for it.
const ENDINGS: [&str; 10] = [
    ".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", ".d.ts", ".json",
];

/// What the compiler makes from which source, so that an import has the first ending.
const COMPILED: [(&str, &[&str]); 4] = [
    (".js", &[".ts", ".tsx", ".d.ts"]),
    (".jsx", &[".tsx"]),
    (".mjs", &[".mts", ".d.mts"]),
    (".cjs", &[".cts", ".d.cts"]),
];

/// The scripts of a checkout.
pub(super) struct Files {
    root: PathBuf,
    pub scripts: BTreeSet<PathBuf>,
    /// Their paths as texts, which are found faster.
    paths: HashSet<String>,
    pub packages: Packages,
    /// The settings for the files of a folder.
    settings: RefCell<HashMap<PathBuf, Rc<Settings>>>,
}

/// The files below a folder that matter, without what git ignores.
#[derive(Default)]
pub(super) struct Sources {
    /// The scripts, and the files with scripts in them.
    pub scripts: Vec<PathBuf>,
    /// Each `package.json`.
    pub packages: Vec<PathBuf>,
}

pub(super) fn sources(root: &Path) -> Sources {
    let is_own = |entry: &ignore::DirEntry| {
        let is_dir = entry.file_type().is_some_and(|it| it.is_dir());
        let name = entry.file_name();
        !is_dir
            || entry.depth() == 0
            || (name != ".git"
                && name != "node_modules"
                && entry.path().join(".git").symlink_metadata().is_err())
    };
    let walk = ignore::WalkBuilder::new(root)
        .hidden(false)
        .filter_entry(is_own)
        .sort_by_file_name(|a, b| a.cmp(b))
        .build();
    let files = walk
        .flatten()
        .filter(|it| it.file_type().is_some_and(|it| it.is_file()));
    let mut found = Sources::default();
    for file in files.map(ignore::DirEntry::into_path) {
        if !extension(&file.to_string_lossy()).is_empty() || is_markup(&file) {
            found.scripts.push(file);
        } else if file.ends_with("package.json") {
            found.packages.push(file);
        }
    }
    found
}

/// `path` without the ending of a script and without `/index`.
fn short(path: &Path) -> String {
    let path = path.to_string_lossy();
    let path = without_extension(&path);
    path.strip_suffix("/index").unwrap_or(path).to_string()
}

fn is_index(file: &Path) -> bool {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    without_extension(&name) == "index"
}

impl Files {
    pub fn new(root: &Path, sources: &Sources) -> Self {
        Self {
            root: root.to_path_buf(),
            scripts: sources.scripts.iter().cloned().collect(),
            paths: sources
                .scripts
                .iter()
                .map(|it| it.to_string_lossy().into_owned())
                .collect(),
            packages: Packages::of(&sources.packages),
            settings: RefCell::default(),
        }
    }

    /// The settings of the project that `file` is in.
    pub fn settings(&self, file: &Path) -> Rc<Settings> {
        self.settings_of(folder(file))
    }

    fn settings_of(&self, folder: &Path) -> Rc<Settings> {
        if let Some(known) = self.settings.borrow().get(folder) {
            return known.clone();
        }
        let above = folder.parent().filter(|it| it.starts_with(&self.root));
        let found = match above.filter(|_| !are_in(folder)) {
            Some(above) => self.settings_of(above),
            None => Rc::new(Settings::of(folder, &self.root)),
        };
        let mut known = self.settings.borrow_mut();
        known.insert(folder.to_path_buf(), found.clone());
        found
    }

    /// The script that `module` in an import of `from` is.
    pub fn find(&self, from: &Path, module: &str) -> Option<PathBuf> {
        let module = module.split('?').next().unwrap_or(module);
        if is_relative(module) {
            return self.script(&normalize(&folder(from).join(module)));
        }
        // `/src/a.js` in a page goes by the folder that a server shows.
        if let Some(path) = module.strip_prefix('/') {
            let mut folders = folder(from).ancestors();
            return folders.find_map(|it| {
                let is_own = it.starts_with(&self.root);
                self.script(&normalize(&it.join(path))).filter(|_| is_own)
            });
        }
        self.by_alias(from, module)
            .map(|(file, _)| file)
            .or_else(|| {
                let paths = self.packages.paths(from, module);
                paths.iter().find_map(|it| self.script(&normalize(it)))
            })
    }

    /// The script that an alias of the settings makes of `module`, and whether that is an alias for
    /// this one file.
    fn by_alias(&self, from: &Path, module: &str) -> Option<(PathBuf, bool)> {
        let settings = self.settings(from);
        settings.aliases.iter().find_map(|alias| {
            // `date-fns` is the package, also beside a file of that name.
            if alias.is_base() && self.packages.depends(from, module) == Some(true) {
                return None;
            }
            let mut paths = alias.paths_of(module);
            let file = paths.find_map(|path| self.script(&normalize(Path::new(&path))))?;
            Some((file, alias.is_for_one()))
        })
    }

    /// The same as `find` for a `module` that names the file, and not the package or the library that
    /// it stands for. Such an import stays when an item moves, and the file goes on showing it.
    pub fn find_itself(&self, from: &Path, module: &str) -> Option<PathBuf> {
        let file = self.find(from, module)?;
        let is_itself = is_relative(module)
            || module.starts_with('/')
            || self.by_alias(from, module).is_some_and(|(_, is_single)| {
                !(is_single && is_index(&file)) && !self.packages.is_apart(from, &file)
            });
        is_itself.then_some(file)
    }

    /// Whether `module` in `from` cannot be told, and can be `file`: `@/lib/a` when the settings of
    /// the bundler have that name.
    pub fn can_be(&self, from: &Path, module: &str, file: &Path) -> bool {
        if is_relative(module) || self.find(from, module).is_some() {
            return false;
        }
        if self.packages.has(module, file) {
            return true;
        }
        let path = without_extension(module).trim_end_matches("/index");
        // `#utils`, which only Node knows.
        let below = match path.split_once('/') {
            Some((_, below)) => below,
            None if path.starts_with(['#', '~', '@']) => &path[1..],
            None => return false,
        };
        !below.is_empty() && short(file).ends_with(&format!("/{below}"))
    }

    fn script(&self, path: &Path) -> Option<PathBuf> {
        let has = |path: String| self.paths.contains(&path).then(|| PathBuf::from(path));
        let text = path.to_string_lossy();
        // The file with this very name comes first.
        let written = has(text.to_string());
        let from_source = || {
            COMPILED.iter().find_map(|(ending, sources)| {
                let base = text.strip_suffix(ending)?;
                sources.iter().find_map(|it| has(format!("{base}{it}")))
            })
        };
        let longer = || ENDINGS.iter().find_map(|it| has(format!("{text}{it}")));
        let index = || {
            let sign = std::path::MAIN_SEPARATOR;
            let index = format!("{text}{sign}index");
            ENDINGS.iter().find_map(|it| has(format!("{index}{it}")))
        };
        written.or_else(from_source).or_else(longer).or_else(index)
    }

    /// How an import in `from` names `to`, in the way in which `like` names `was` there: with an
    /// alias, and with the ending of the script that the compiler makes, or without one.
    pub fn name(&self, from: &Path, to: &Path, like: &str, was: &Path) -> String {
        let of = |file: &Path| extension(&file.to_string_lossy());
        let ending = |written: &str| match (written, of(to)) {
            (".ts" | ".tsx" | ".mts" | ".cts" | ".d.ts", own) => own,
            (_, ".mjs" | ".mts") => ".mjs",
            (_, ".cjs" | ".cts") => ".cjs",
            ("", _) => "",
            (_, own @ (".js" | ".jsx")) => own,
            (".jsx", ".tsx") if of(was) == ".tsx" => ".jsx",
            _ => ".js",
        };
        let finish = |path: &str, ending: &str| {
            let path = without_extension(path);
            let short = path.strip_suffix("/index");
            match short.filter(|it| ending.is_empty() && *it != "." && !like.ends_with("index")) {
                Some(short) => short.to_string(),
                None => format!("{path}{ending}"),
            }
        };
        let written = extension(like);
        if let Some(path) = like.strip_prefix('/') {
            let mut tops = folder(from).ancestors();
            let top = tops.find(|it| self.script(&normalize(&it.join(path))).is_some());
            if let Some(path) = top.and_then(|it| to.strip_prefix(it).ok()) {
                let path = path.to_string_lossy().replace('\\', "/");
                return finish(&format!("/{path}"), ending(written));
            }
        }
        if !is_relative(like) {
            let is_same = to == was && self.find(from, like).as_deref() == Some(to);
            // A package does not import itself by its name.
            if is_same && !self.packages.has(like, from) {
                return like.to_string();
            }
            let settings = self.settings(from);
            let of_like = settings.aliases.iter();
            let mut of_like =
                of_like.filter(|it| it.has_star && it.paths_of(like).next().is_some());
            let path = to.to_string_lossy();
            let paths = [path.to_string(), without_extension(&path).to_string()];
            let named = of_like.find_map(|alias| paths.iter().find_map(|it| alias.name_of(it)));
            if let Some(name) = named {
                return finish(&name, ending(written));
            }
        }
        // No path leads out of a package, unless they do that here.
        let has_left = is_relative(like) && self.packages.is_apart(from, was);
        let is_named =
            !is_relative(like) && self.packages.has(like, to) && self.packages.is_apart(from, to);
        if (is_named || (!has_left && self.packages.needs_name(from, to)))
            && let Some(name) = self.package_name(to)
        {
            return name;
        }
        let written = match self.usual_ending(from) {
            usual if !usual.is_empty() && !is_relative(like) => usual,
            _ => written,
        };
        finish(&relative_import_specifier(from, to), ending(written))
    }

    /// The ending that a relative path in `file` has to have, or none where it can be left out.
    pub fn usual_ending(&self, file: &Path) -> &'static str {
        let settings = self.settings(file);
        match Language::of(file) == Some(Language::JavaScript) {
            // Node wants the whole name, and a bundler takes it.
            true => ".js",
            false if !settings.has_endings => "",
            // Node runs the sources themselves.
            false if settings.has_own_endings => ".ts",
            false => ".js",
        }
    }

    /// The name by which other packages can import `file`, or else that of its package.
    fn package_name(&self, file: &Path) -> Option<String> {
        let own = self.names_of(file).into_iter().next();
        own.or_else(|| self.packages.around(file).map(String::from))
    }

    /// The names by which other packages import `file`: that of its package, with a path or without
    /// one.
    pub fn names_of(&self, file: &Path) -> Vec<String> {
        let mut names = self.packages.names_for(file);
        names.retain(|it| self.find_package(file, it).as_deref() == Some(file));
        names
    }

    fn find_package(&self, from: &Path, module: &str) -> Option<PathBuf> {
        let paths = self.packages.paths(from, module);
        paths.iter().find_map(|it| self.script(&normalize(it)))
    }

    /// The words by one of which a text has to name `file` in an import, when that stands in the
    /// folder of `from`.
    pub fn words_of(&self, file: &Path, from: &Path) -> Vec<String> {
        let path = file.to_string_lossy();
        let path = without_extension(&path);
        let last = |path: &str| path.rsplit(['/', '\\']).next().unwrap_or(path).to_string();
        let mut words = vec![last(path)];
        words.extend(self.packages.around(file).map(String::from));
        if let Some(folder) = path.strip_suffix("/index") {
            // `from "../lib"`, `from "."` and `from "../"`.
            let ends = [".\"", ".'", "./\"", "./'"];
            words.extend(ends.iter().map(|it| it.to_string()).chain([last(folder)]));
        }
        let paths = [
            file.to_string_lossy().to_string(),
            path.to_string(),
            short(file),
        ];
        let settings = self.settings(from);
        let aliases = settings.aliases.iter().filter(|it| !it.is_base());
        words.extend(aliases.filter_map(|alias| paths.iter().find_map(|it| alias.name_of(it))));
        words
    }
}

/// Whether something is at `path` that an import can mean, whatever git says of it.
pub(super) fn is_on_disk(path: &Path) -> bool {
    let text = path.to_string_lossy();
    let text = text.split('?').next().unwrap_or(&text);
    let path = Path::new(text);
    let mut longer = ENDINGS.iter().flat_map(|it| {
        let index = path.join(format!("index{it}"));
        [PathBuf::from(format!("{text}{it}")), index]
    });
    path.is_file() || longer.any(|it| it.is_file())
}

pub(super) fn is_relative(module: &str) -> bool {
    module.starts_with("./") || module.starts_with("../") || module == "." || module == ".."
}

pub(super) fn folder(file: &Path) -> &Path {
    file.parent().unwrap_or(Path::new(""))
}

#[cfg(test)]
#[path = "files_tests.rs"]
mod tests;
