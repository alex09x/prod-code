/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Uses in targets the index has no data for, looked for by name (#2411).
//!
//! `ridx/safeDelete` refuses an item the index has a use of. A use in a target without an index,
//! such as a unit test behind a crate that does not compile, is none it knows, and the item was
//! deleted under it. The sources of those packages are read for the name instead: a place that
//! has it may be a use, and nothing is deleted.

use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// A workspace root and its packages with a target the index lacks.
pub(super) type Lacking = (PathBuf, BTreeSet<String>);

/// An item about to be deleted.
pub(super) struct Deletion {
    file: PathBuf,
    pub name: String,
    /// The text the edit removes, as `(line, character)` ranges in UTF-16 units.
    ranges: Vec<((u64, u64), (u64, u64))>,
}

impl Deletion {
    /// Reads the name at the position of `params`, and what `edit` removes from its file.
    pub fn read(params: &Value, edit: &Value) -> Option<Self> {
        let uri = params.pointer("/textDocument/uri")?.as_str()?;
        let file = path_of(uri)?;
        let at = |value: &Value| Some((value["line"].as_u64()?, value["character"].as_u64()?));
        let position = at(params.get("position")?)?;
        let text = std::fs::read_to_string(&file).ok()?;
        let line = text.lines().nth(usize::try_from(position.0).ok()?)?;
        let name = words(line)
            .find(|(from, word)| {
                (*from..=from + word.encode_utf16().count() as u64).contains(&position.1)
            })?
            .1
            .to_string();
        let mut ranges = Vec::new();
        let changes = edit.get("changes").and_then(Value::as_object);
        let whole = edit.get("documentChanges").and_then(Value::as_array);
        let edits = changes
            .into_iter()
            .flatten()
            .map(|(uri, edits)| (uri.as_str(), edits))
            .chain(whole.into_iter().flatten().filter_map(|change| {
                Some((
                    change.pointer("/textDocument/uri")?.as_str()?,
                    change.get("edits")?,
                ))
            }));
        for (uri, edits) in edits {
            if path_of(uri).as_ref() != Some(&file) {
                continue;
            }
            for edit in edits.as_array().into_iter().flatten() {
                ranges.push((at(&edit["range"]["start"])?, at(&edit["range"]["end"])?));
            }
        }
        Some(Self { file, name, ranges })
    }

    /// The first place outside the deleted text that has the name, in a package of `lacking`:
    /// `path:line` below its root.
    pub fn named_in(&self, lacking: &[Lacking]) -> Option<String> {
        lacking.iter().find_map(|(root, packages)| {
            let mut found = None;
            self.search(root, root, None, packages, &mut found);
            found
        })
    }

    fn search(
        &self,
        root: &Path,
        dir: &Path,
        package: Option<&str>,
        packages: &BTreeSet<String>,
        found: &mut Option<String>,
    ) {
        let own = std::fs::read_to_string(dir.join("Cargo.toml"))
            .ok()
            .and_then(|manifest| package_name(&manifest));
        let package = own.as_deref().or(package);
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        paths.sort();
        for path in paths {
            if found.is_some() {
                return;
            }
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if path.is_symlink() || name.starts_with('.') || name == "target" {
                continue;
            }
            if path.is_dir() {
                self.search(root, &path, package, packages, found);
            } else if name.ends_with(".rs") && package.is_some_and(|own| packages.contains(own)) {
                *found = self.line_with_name(&path).map(|line| {
                    let shown = path.strip_prefix(root).unwrap_or(&path);
                    format!("{}:{line}", shown.display())
                });
            }
        }
    }

    fn line_with_name(&self, path: &Path) -> Option<usize> {
        let text = String::from_utf8_lossy(&std::fs::read(path).ok()?).into_owned();
        let edited = path == self.file;
        let line = text.lines().enumerate().find(|(number, line)| {
            words(line).any(|(from, word)| {
                let at = (*number as u64, from);
                let deleted = |(start, end): &((u64, u64), (u64, u64))| *start <= at && at < *end;
                word == self.name && !(edited && self.ranges.iter().any(deleted))
            })
        })?;
        Some(line.0 + 1)
    }
}

fn path_of(uri: &str) -> Option<PathBuf> {
    url::Url::parse(uri).ok()?.to_file_path().ok()
}

/// The identifiers of `line`, each with the UTF-16 column it starts at.
fn words(line: &str) -> impl Iterator<Item = (u64, &str)> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    line.split(move |c| !is_word(c))
        .filter(|word| !word.is_empty())
        .map(move |word| {
            let from = word.as_ptr() as usize - line.as_ptr() as usize;
            (line[..from].encode_utf16().count() as u64, word)
        })
}

/// `name` of the `[package]` table.
fn package_name(manifest: &str) -> Option<String> {
    let mut in_package = false;
    manifest.lines().map(str::trim).find_map(|line| {
        if line.starts_with('[') {
            in_package = line == "[package]";
            return None;
        }
        let (key, value) = line.split_once('=')?;
        (in_package && key.trim() == "name")
            .then(|| value.trim().trim_matches(['"', '\'']).to_string())
    })
}

#[cfg(test)]
#[path = "uncovered_tests.rs"]
mod tests;
