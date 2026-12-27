/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Packages of the checkout that depend on those of a workspace and are no part of it, such as `fuzz`.

use super::spelling::{dependencies, path_in};
use super::{filesystem, normalize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The manifests of the packages that depend on one of `known` by a path, or on one that does.
pub(super) fn dependents(root: &Path, known: &BTreeSet<PathBuf>) -> BTreeSet<PathBuf> {
    let all = manifests(root).into_iter();
    let all = all.filter(|it| !known.contains(it) && filesystem::no_links(root, it).is_ok());
    let all: Vec<(PathBuf, BTreeSet<PathBuf>)> = all
        .filter_map(|it| {
            let needs = needs(&it)?;
            Some((it, needs))
        })
        .collect();
    let mut found = BTreeSet::new();
    loop {
        let is_new = |(it, needs): &&(PathBuf, BTreeSet<PathBuf>)| {
            !found.contains(it)
                && needs
                    .iter()
                    .any(|it| known.contains(it) || found.contains(it))
        };
        let Some((next, _)) = all.iter().find(is_new) else {
            return found;
        };
        found.insert(next.clone());
    }
}

/// The manifests that git lists. Those in `target` and in vendored sources are none of the project.
fn manifests(root: &Path) -> Vec<PathBuf> {
    let output = std::process::Command::new("git")
        .current_dir(root)
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
        ])
        .args(["Cargo.toml", "*/Cargo.toml"])
        .output();
    let Ok(output) = output.map(|it| it.stdout) else {
        return Vec::new();
    };
    let names = output.split(|it| *it == 0).filter(|it| !it.is_empty());
    let names = names.map(|it| String::from_utf8_lossy(it).into_owned());
    names.map(|it| normalize(&root.join(it))).collect()
}

/// The manifests of what a package depends on by a path. `None` for one that cannot be read.
fn needs(manifest: &Path) -> Option<BTreeSet<PathBuf>> {
    let doc: toml::Value = toml::from_str(&std::fs::read_to_string(manifest).ok()?).ok()?;
    doc.get("package")?.get("name")?;
    let tables = [false, true].into_iter();
    let tables = tables.flat_map(|is_build| dependencies(&doc, is_build));
    let paths = tables
        .flat_map(|table| table.iter())
        .filter_map(|(binding, spec)| {
            let (path, _) = path_in(manifest, spec, binding).ok()?;
            Some(normalize(&path?.join("Cargo.toml")))
        });
    Some(paths.collect())
}
