/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The packages of a checkout, which import each other by their names.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::files::folder;
use crate::move_polyglot::specifiers::without_extension;

/// The folders with what is built from `src`.
const BUILT: [&str; 8] = ["dist", "build", "lib", "out", "esm", "cjs", "es", "types"];

struct Package {
    folder: PathBuf,
    text: String,
    settings: Value,
}

/// The packages by their names. An example can have the name of another one.
pub(super) struct Packages {
    named: BTreeMap<String, Vec<Package>>,
}

/// The name of the package in `module`, `@shop/lib/deep`, and what comes behind it.
fn parts_of(module: &str) -> (&str, &str) {
    let slashes = if module.starts_with('@') { 1 } else { 0 };
    let end = module.match_indices('/').nth(slashes);
    let end = end.map_or(module.len(), |(at, _)| at);
    (&module[..end], module[end..].trim_start_matches('/'))
}

/// `path` and where its source can be: `dist/esm/index.js` comes from `src/index.ts`.
pub(super) fn sources_of(path: &str) -> Vec<String> {
    let path = path.trim_start_matches("./");
    let mut source = path;
    while let Some((first, rest)) = source.split_once('/') {
        if !BUILT.contains(&first) {
            break;
        }
        source = rest;
    }
    let mut found = vec![path.to_string()];
    if source != path {
        let source = without_extension(source);
        found.extend([format!("src/{source}"), source.to_string()]);
    }
    found
}

impl Packages {
    /// Those that the `package.json` in `files` describe.
    pub fn of(files: &[PathBuf]) -> Self {
        let mut named: BTreeMap<String, Vec<Package>> = BTreeMap::new();
        for file in files {
            let text = std::fs::read_to_string(file).unwrap_or_default();
            let settings: Value = serde_json::from_str(&text).unwrap_or_default();
            if let Some(name) = settings["name"].as_str().map(String::from) {
                let folder = folder(file).to_path_buf();
                let same = named.entry(name).or_default();
                same.push(Package {
                    folder,
                    text,
                    settings,
                });
            }
        }
        Self { named }
    }

    /// Whether `file` is in the package that `module` names.
    pub fn has(&self, module: &str, file: &Path) -> bool {
        let named = self.named.get(parts_of(module).0).into_iter().flatten();
        named.into_iter().any(|it| file.starts_with(&it.folder))
    }

    fn nearest(&self, file: &Path) -> Option<(&str, &Package)> {
        let all = self.named.iter();
        let all = all.flat_map(|(name, it)| it.iter().map(move |it| (name.as_str(), it)));
        let around = all.filter(|(_, it)| file.starts_with(&it.folder));
        around.max_by_key(|(_, it)| it.folder.components().count())
    }

    /// The name of the package that `file` is in.
    pub fn around(&self, file: &Path) -> Option<&str> {
        self.nearest(file).map(|(name, _)| name)
    }

    /// Whether the two files are in different packages.
    pub fn is_apart(&self, one: &Path, other: &Path) -> bool {
        let folder = |file: &Path| self.nearest(file).map(|(_, it)| it.folder.clone());
        folder(one) != folder(other)
    }

    /// Whether `from` has to name the package of `to` to have something of it. That of a folder around
    /// `from` is none for it, and one inside its own is only when it says that it needs it.
    pub fn needs_name(&self, from: &Path, to: &Path) -> bool {
        let (Some((_, own)), Some((name, other))) = (self.nearest(from), self.nearest(to)) else {
            return false;
        };
        let is_inside = to.starts_with(&own.folder);
        own.folder != other.folder
            && !from.starts_with(&other.folder)
            && (!is_inside || self.depends(from, name) == Some(true))
    }

    /// Whether the package of `from` says that it needs the one that `module` names. `None` when no
    /// package is around it.
    pub fn depends(&self, from: &Path, module: &str) -> Option<bool> {
        let (_, package) = self.nearest(from)?;
        let name = parts_of(module).0;
        let kinds = [
            "dependencies",
            "devDependencies",
            "peerDependencies",
            "optionalDependencies",
        ];
        Some(
            kinds
                .iter()
                .any(|it| package.settings[it][name].is_string()),
        )
    }

    /// Whether nobody outside of the checkout can have the package around `file`.
    pub fn is_private(&self, file: &Path) -> bool {
        let settings = self.nearest(file).map(|(_, it)| &it.settings);
        settings.is_none_or(|it| it["private"] == true)
    }

    /// Whether a `package.json` around `file` names it: as its entry, or in a command.
    pub fn names_file(&self, file: &Path) -> bool {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let packages = self.named.values().flatten();
        let mut around = packages.filter(|it| file.starts_with(&it.folder));
        around.any(|it| it.text.contains(&*name))
    }

    /// The names that could be those of `file` for other packages.
    pub fn names_for(&self, file: &Path) -> Vec<String> {
        let Some((name, package)) = self.nearest(file) else {
            return Vec::new();
        };
        let mut names = vec![name.to_string()];
        let path = file.strip_prefix(&package.folder).unwrap_or(file);
        let path = path.to_string_lossy().replace('\\', "/");
        let path = without_extension(&path);
        let entries = package.settings["exports"]
            .as_object()
            .into_iter()
            .flatten();
        for (entry, value) in entries.filter(|(entry, _)| entry.starts_with("./")) {
            let Some((before, after)) = entry[1..].split_once('*') else {
                names.push(format!("{name}{}", &entry[1..]));
                continue;
            };
            let mut paths = Vec::new();
            texts(value, "*", &mut paths);
            for target in paths.iter().flat_map(|it| sources_of(it)) {
                let target = without_extension(&target);
                let star = target.split_once('*');
                let star = star.and_then(|(start, end)| {
                    path.strip_prefix(start).and_then(|it| it.strip_suffix(end))
                });
                names.extend(star.map(|star| format!("{name}{before}{star}{after}")));
            }
        }
        names
    }

    /// Where the script can be that `module` in `from` is, the best guess first.
    pub fn paths(&self, from: &Path, module: &str) -> Vec<PathBuf> {
        let (name, below) = parts_of(module);
        let packages = self.named.get(name).into_iter().flatten();
        // The nearest one, of several.
        let shared = |it: &&Package| {
            let parts = it.folder.components().zip(from.components());
            parts.take_while(|(one, other)| one == other).count()
        };
        let packages: Vec<&Package> = packages.into_iter().collect();
        let Some(package) = packages.into_iter().rev().max_by_key(shared) else {
            return Vec::new();
        };
        let settings = &package.settings;
        let mut written = Vec::new();
        exported(&settings["exports"], below, &mut written);
        if below.is_empty() {
            let fields = ["source", "types", "typings", "module", "main"];
            let fields = fields.iter().filter_map(|it| settings[it].as_str());
            written.extend(fields.map(String::from));
            written.extend(["src/index", "index"].map(String::from));
        } else {
            written.extend([below.to_string(), format!("src/{below}")]);
        }
        let paths = written.iter().flat_map(|it| sources_of(it));
        paths.map(|it| package.folder.join(it)).collect()
    }
}

/// The paths that `exports` has for what is `below` the name of the package, under any condition.
fn exported(exports: &Value, below: &str, found: &mut Vec<String>) {
    let entries = exports.as_object().into_iter().flatten();
    let mut entries = entries.filter(|(name, _)| name.starts_with('.')).peekable();
    if entries.peek().is_none() && below.is_empty() {
        return texts(exports, "", found);
    }
    let wanted = match below {
        "" => ".".to_string(),
        below => format!("./{below}"),
    };
    for (name, value) in entries {
        match name.split_once('*') {
            None if *name == wanted => texts(value, "", found),
            None => {}
            Some((before, after)) => {
                let star = wanted.strip_prefix(before);
                if let Some(star) = star.and_then(|it| it.strip_suffix(after)) {
                    texts(value, star, found);
                }
            }
        }
    }
}

/// Every text in `value`, with `star` in place of its star.
pub(super) fn texts(value: &Value, star: &str, found: &mut Vec<String>) {
    match value {
        Value::String(it) => found.push(it.replace('*', star)),
        Value::Array(more) => more.iter().for_each(|it| texts(it, star, found)),
        Value::Object(more) => more.values().for_each(|it| texts(it, star, found)),
        _ => {}
    }
}
