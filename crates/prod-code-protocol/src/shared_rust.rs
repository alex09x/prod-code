/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Cargo projects of one checkout that compile the same file, by `#[path]` or `include!`. One Rust
//! server has to load them all: a server for each knows nothing of the uses in the other ones, and a
//! file that lies beside the packages belonged to none of them (#2456).
//!
//! Only a checkout without a `Cargo.toml` at its top is looked at. The client asks which files go to
//! the server at the top, and the gateway which projects that server opens, so both go by this.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use crate::source_roots::{MAX_SEARCH_DEPTH, SKIPPED_DIRS};

/// Those projects, and what they share. All paths are below the checkout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SharedRust {
    /// The folder of each project: of its Cargo workspace, where it has one.
    pub projects: BTreeSet<PathBuf>,
    /// The files in no package that they compile.
    pub files: BTreeSet<PathBuf>,
}

impl SharedRust {
    /// Goes by `files`, the paths below `root` of all of its files. Reads those in Rust.
    pub fn of(root: &Path, files: &BTreeSet<PathBuf>) -> Self {
        let manifests = files.iter().filter(|it| it.ends_with("Cargo.toml"));
        let packages: BTreeSet<&Path> = manifests.filter_map(|it| it.parent()).collect();
        if packages.is_empty() || packages.contains(Path::new("")) {
            return Self::default();
        }
        let checkout = Checkout {
            root,
            files,
            packages,
        };
        checkout.shared()
    }

    /// The same for the copy of a checkout on a node, which has only what the client has sent and what
    /// was built there.
    pub fn in_copy(root: &Path) -> Self {
        if root.join("Cargo.toml").is_file() {
            return Self::default();
        }
        let mut files = BTreeSet::new();
        let mut left = vec![(PathBuf::new(), 1)];
        while let Some((folder, depth)) = left.pop() {
            let entries = std::fs::read_dir(root.join(&folder)).into_iter().flatten();
            for entry in entries.flatten() {
                let name = entry.file_name();
                let is_folder = entry.file_type().is_ok_and(|it| it.is_dir());
                let shown = name.to_string_lossy();
                let is_left_out = shown.starts_with('.') || SKIPPED_DIRS.contains(&&*shown);
                if !is_folder {
                    files.insert(folder.join(name));
                } else if depth < MAX_SEARCH_DEPTH && !is_left_out {
                    left.push((folder.join(name), depth + 1));
                }
            }
        }
        Self::of(root, &files)
    }

    /// Whether the server at the top of the checkout answers for `path`: a file or folder of one of
    /// these projects, or what lies beside a shared file, as the next one will be written there.
    pub fn has(&self, path: &Path) -> bool {
        let is_beside = |it: &PathBuf| {
            it.parent()
                .is_some_and(|it| it == path || path.parent() == Some(it))
        };
        self.projects.iter().any(|it| path.starts_with(it)) || self.files.iter().any(is_beside)
    }
}

struct Checkout<'c> {
    root: &'c Path,
    files: &'c BTreeSet<PathBuf>,
    packages: BTreeSet<&'c Path>,
}

impl Checkout<'_> {
    fn package_of(&self, file: &Path) -> Option<&Path> {
        let mut above = file.ancestors().skip(1);
        above.find_map(|it| self.packages.get(it).copied())
    }

    /// The folder of the Cargo workspace that has the package, or its own one.
    fn project_of(&self, package: &Path) -> PathBuf {
        let mut above = package.ancestors().filter(|it| self.packages.contains(it));
        let is_workspace = |it: &&Path| {
            let manifest = std::fs::read_to_string(self.root.join(it).join("Cargo.toml"));
            let manifest = manifest.unwrap_or_default();
            manifest.lines().any(|line| {
                let line = line.trim();
                line.starts_with("[workspace]") || line.starts_with("[workspace.")
            })
        };
        above.find(is_workspace).unwrap_or(package).to_path_buf()
    }

    fn shared(&self) -> SharedRust {
        // Files that a package compiles and does not have, each with these packages.
        let mut users: BTreeMap<PathBuf, BTreeSet<&Path>> = BTreeMap::new();
        let mut left = Vec::new();
        let sources = self.files.iter().filter(|it| is_rust(it));
        for (file, package) in sources.filter_map(|it| Some((it, self.package_of(it)?))) {
            for named in self.named_in(file, false) {
                if self.package_of(&named) != Some(package) {
                    left.push((named, package));
                }
            }
        }
        while let Some((file, package)) = left.pop() {
            if !users.entry(file.clone()).or_default().insert(package) {
                continue;
            }
            // What a file in no package leads to goes to the packages that compile the file.
            if self.package_of(&file).is_none() {
                let named = self.named_in(&file, true).into_iter();
                left.extend(named.map(|it| (it, package)));
            }
        }
        let mut shared = SharedRust::default();
        for (file, packages) in users {
            let own = self.package_of(&file);
            let projects = packages.into_iter().chain(own);
            let projects: BTreeSet<PathBuf> = projects.map(|it| self.project_of(it)).collect();
            // A file of the same workspace is no news to its server.
            let is_known = projects.len() == 1 && projects.iter().any(|it| file.starts_with(it));
            if !is_known {
                shared.projects.extend(projects);
                shared.files.extend(own.is_none().then_some(file));
            }
        }
        shared
    }

    /// The files that `file` names by `#[path = ".."]` and `include!("..")`, and by `mod name;` too if
    /// `with_modules`. A comment that has one can name a file too many, which costs nothing.
    fn named_in(&self, file: &Path, with_modules: bool) -> Vec<PathBuf> {
        let text = std::fs::read_to_string(self.root.join(file)).unwrap_or_default();
        let folder = file.parent().unwrap_or(Path::new(""));
        let mut named: Vec<PathBuf> = Vec::new();
        for sign in ["path", "include!"] {
            let behind = text
                .match_indices(sign)
                .map(|(at, _)| &text[at + sign.len()..]);
            let paths = behind.filter_map(|it| literal_behind(it, sign == "path"));
            named.extend(paths.filter_map(|it| below(&folder.join(it))));
        }
        if with_modules {
            let own = folder.join(file.file_stem().unwrap_or_default());
            for name in text.lines().filter_map(module_of) {
                for folder in [folder, &own] {
                    named.push(folder.join(format!("{name}.rs")));
                    named.push(folder.join(name).join("mod.rs"));
                }
            }
        }
        named.retain(|it| is_rust(it) && self.files.contains(it));
        named
    }
}

fn is_rust(file: &Path) -> bool {
    file.extension().is_some_and(|it| it == "rs")
}

/// `../x.rs` of ` = "../x.rs"]`, and of `("../x.rs")`.
fn literal_behind(text: &str, is_attribute: bool) -> Option<&str> {
    let text = text.trim_start();
    let text = match is_attribute {
        true => text.strip_prefix('='),
        false => text.strip_prefix(['(', '[', '{']),
    };
    let text = text?.trim_start().strip_prefix('"')?;
    text.split_once('"').map(|(it, _)| it)
}

/// `name` of `pub(crate) mod name;`.
fn module_of(line: &str) -> Option<&str> {
    let line = line.split("//").next()?.trim().strip_suffix(';')?;
    let (before, name) = line.rsplit_once(char::is_whitespace)?;
    let is_module = before == "mod" || before.ends_with(" mod");
    is_module.then(|| name.trim_start_matches("r#"))
}

/// `path` without `..` in it, unless it leads out of the checkout.
fn below(path: &Path) -> Option<PathBuf> {
    let mut own = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(it) => own.push(it),
            Component::ParentDir => own.pop().then_some(())?,
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(own)
}

#[cfg(test)]
#[path = "shared_rust_tests.rs"]
mod tests;
