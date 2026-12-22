/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The files of the checkout as the change left them, and as they were before it.

use super::ChangedFile;
use std::cell::OnceCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Files read while looking for the ones that name something, and the largest of them.
const MAX_READ: usize = 20_000;
const MAX_TEXT_BYTES: u64 = 512 * 1024;

pub(super) struct Tree<'a> {
    pub root: &'a Path,
    gone: HashSet<&'a str>,
    listed: OnceCell<Vec<String>>,
}

impl<'a> Tree<'a> {
    pub fn new(root: &'a Path, changed: &'a [ChangedFile]) -> Self {
        Self {
            root,
            gone: changed
                .iter()
                .filter(|file| file.gone)
                .map(|file| file.path.as_str())
                .collect(),
            listed: OnceCell::new(),
        }
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        if relative.is_empty() {
            self.root.to_path_buf()
        } else {
            self.root.join(relative)
        }
    }

    pub fn has(&self, relative: &str) -> bool {
        self.path(relative).is_file()
    }

    /// Whether the file is there, or was until this change.
    pub fn had(&self, relative: &str) -> bool {
        self.gone.contains(relative) || self.has(relative)
    }

    pub fn text(&self, relative: &str) -> Option<String> {
        std::fs::read_to_string(self.path(relative)).ok()
    }

    /// The committed text of a file, for what an edit must not decide.
    pub fn committed(&self, relative: &str) -> Option<String> {
        let spec = format!("HEAD:./{relative}");
        let bytes = crate::sync::git::git_output(self.root, ["show", spec.as_str()]).ok()?;
        String::from_utf8(bytes).ok()
    }

    /// The checkout's files, without the ignored ones.
    pub fn listed(&self) -> &[String] {
        self.listed.get_or_init(|| {
            crate::sync::git::git_listed_files(self.root, self.root)
                .unwrap_or_else(|| self.walked())
        })
    }

    fn walked(&self) -> Vec<String> {
        let mut files: Vec<String> = ignore::WalkBuilder::new(self.root)
            .build()
            .flatten()
            .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
            .filter_map(|entry| {
                let path = entry.path().strip_prefix(self.root).ok()?;
                Some(path.to_str()?.replace('\\', "/"))
            })
            .collect();
        files.sort();
        files
    }

    /// The files under `dir`, with their names relative to it.
    pub fn under<'t>(&'t self, dir: &'t str) -> impl Iterator<Item = &'t str> {
        self.listed()
            .iter()
            .filter_map(move |file| inside(file, dir))
    }

    /// Calls `visit` with every listed file that `wanted` picks and its text. False when the
    /// checkout has more of them than are read.
    pub fn read_each(
        &self,
        wanted: impl Fn(&str) -> bool,
        mut visit: impl FnMut(&str, &str),
    ) -> bool {
        let mut left = MAX_READ;
        for file in self.listed().iter().filter(|file| wanted(file)) {
            if left == 0 {
                return false;
            }
            left -= 1;
            let path = self.path(file);
            let small = std::fs::metadata(&path)
                .is_ok_and(|metadata| metadata.is_file() && metadata.len() <= MAX_TEXT_BYTES);
            if small && let Ok(text) = std::fs::read_to_string(&path) {
                visit(file, &text);
            }
        }
        true
    }
}

/// `file` relative to `dir`, when it is in it.
pub(super) fn inside<'t>(file: &'t str, dir: &str) -> Option<&'t str> {
    if dir.is_empty() {
        return Some(file);
    }
    file.strip_prefix(dir)?.strip_prefix('/')
}

/// The directory of `path`, `""` for the checkout's own.
pub(super) fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

pub(super) fn name_of(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// `dir` and the directories above it, nearest first, ending with the checkout's own.
pub(super) fn upwards(dir: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(dir), |dir| (!dir.is_empty()).then(|| dir_of(dir)))
}

pub(super) fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}
