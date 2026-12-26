/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What the loaded index of a ridx that goes by the text on disk does not have yet, and the words
//! for it under an answer.

use serde_json::Value;
use std::path::Path;
use std::time::Duration;

use super::index_failure;

/// How long the comparison of an index with files that did not change takes at most. What the index
/// says after it is final, so a question is worth holding for that long.
pub(super) const COMPARED_WITHIN: Duration = Duration::from_secs(2);

/// What an answer of now does without.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Lacking<'a> {
    /// The changed files that the index does not have, named below their root.
    pub files: Vec<&'a str>,
    /// For how long a server that has just started compares its index with the files, or builds it
    /// anew. Before that is done it names only the files that changed since it started.
    pub comparing: Option<Duration>,
    /// Why the last run failed. Nothing is on its way until a file changes again.
    pub failure: Option<String>,
}

/// Whether a change of `file` can change what any name stands for: it says what Cargo builds, and
/// with which features and compiler.
fn is_about_the_build(file: &str) -> bool {
    let name = file.rsplit('/').next().unwrap_or(file);
    let files = [
        "Cargo.toml",
        "Cargo.lock",
        "build.rs",
        "rust-toolchain",
        "rust-toolchain.toml",
    ];
    files.contains(&name)
        || Path::new(file)
            .parent()
            .is_some_and(|dir| dir.ends_with(".cargo"))
}

/// The files of a `ridx/status` member as they are named below `root`.
pub(super) fn below_root<'a>(root: &'a Value, files: &'a Value) -> Vec<&'a str> {
    let base = root["root"].as_str().unwrap_or_default();
    let files = files.as_array().into_iter().flatten();
    let below = |file: &'a str| {
        let file = file.strip_prefix(base).unwrap_or(file);
        file.trim_start_matches('/')
    };
    files.filter_map(Value::as_str).map(below).collect()
}

/// What an answer of now does without. `None` when it would say too little: ridx does not go by the
/// text on disk, there is no index, or a change is about the build and its run is going.
pub(super) fn lacking(status: &Value) -> Option<Lacking<'_>> {
    let mut lacks = Lacking {
        failure: index_failure(status),
        ..Lacking::default()
    };
    for root in status["roots"].as_array()? {
        // Only a server that goes by the text on disk names the files its index is older than. It
        // knows none before it has compared them, and says null.
        let outdated = root.get("outdatedFiles")?;
        let files = root["changedFiles"].as_array()?;
        // It names a hundred files at most. After a run that failed, nothing is taken from them.
        let is_cut = lacks.failure.is_none() && root["changedFileCount"] != files.len();
        if root["indexed"] != true || is_cut {
            return None;
        }
        if outdated.is_null() && root["building"] == true {
            let since = root["buildingForMs"].as_u64().unwrap_or_default();
            lacks.comparing = lacks.comparing.max(Some(Duration::from_millis(since)));
        }
        lacks.files.extend(below_root(root, &root["changedFiles"]));
    }
    let is_for_the_run =
        lacks.failure.is_none() && lacks.files.iter().any(|f| is_about_the_build(f));
    (!is_for_the_run).then_some(lacks)
}

/// Whether an answer of now takes the changed files into account, by the text that they have.
pub(super) fn goes_by_text(status: &Value) -> bool {
    lacking(status).is_some()
}

/// "a.rs", "a.rs and b.rs", "a.rs, b.rs and 3 more".
pub(super) fn listed(files: &[&str], count: usize) -> String {
    match files {
        [] => String::new(),
        [file] if count <= 1 => (*file).to_string(),
        [file] => format!("{file} and {} more", count - 1),
        [one, two] if count <= 2 => format!("{one} and {two}"),
        [one, two, ..] => format!("{one}, {two} and {} more", count - 2),
    }
}

/// What stands under an answer that comes from the index of before the run that failed.
pub(super) fn note_of_failure(failure: &str) -> String {
    format!(
        "{failure}. This answer comes from the index of before that, so it can lack what changed \
         since. The next change of a file starts another build"
    )
}

/// What stands under the answer about one place when the first run failed, so there is no index.
pub(super) fn note_without_index(failure: &str) -> String {
    format!("{failure}. There is no index, so this answer goes by the text of the file alone")
}

impl Lacking<'_> {
    /// What stands under the type of something in the open document `asked`, named as the changed
    /// files are. ridx knows the text of that one. A type that comes from another file is the one
    /// that the index has.
    pub(super) fn note_on_types(&self, asked: Option<&str>) -> Option<String> {
        if self.failure.is_some() || self.comparing.is_some() {
            return self.note();
        }
        let others = self
            .files
            .iter()
            .copied()
            .filter(|file| asked != Some(*file));
        let others: Vec<&str> = others.collect();
        let files = listed(&others, others.len());
        let changed = match others.len() {
            0 => return None,
            1 => "changed and is",
            _ => "changed and are",
        };
        Some(format!(
            "{files} {changed} not in the index yet. A type that comes from there can be the one of \
             before. Ask again in half a minute if this one does"
        ))
    }

    /// What stands under an answer that did without this. `None` when nothing is lacking.
    pub(super) fn note(&self) -> Option<String> {
        if let Some(failure) = &self.failure {
            return Some(note_of_failure(failure));
        }
        let files = listed(&self.files, self.files.len());
        if self.comparing.is_some() {
            let since = match self.files.is_empty() {
                true => String::new(),
                false => format!(". Since then {files} changed"),
            };
            return Some(format!(
                "the server has just started and compares its index with the files, or builds it \
                 anew{since}. This answer goes by the saved text of Rust files. If a manifest, a \
                 type or generated code changed since the index was built, ask again in a minute"
            ));
        }
        let changed = match self.files.len() {
            0 => return None,
            1 => "changed and is",
            _ => "changed and are",
        };
        Some(format!(
            "{files} {changed} not in the index yet. This answer goes by the saved text of Rust \
             files. If that change gives something another type or generates code, ask again in \
             half a minute"
        ))
    }
}

#[cfg(test)]
#[path = "lacking_tests.rs"]
mod tests;
