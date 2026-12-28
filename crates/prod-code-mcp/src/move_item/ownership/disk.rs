/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The checkout as it is on disk. A move asks for the same files over and over, and reads each once.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

#[derive(Default)]
pub(crate) struct Disk {
    texts: Mutex<HashMap<PathBuf, Option<Arc<str>>>>,
}

impl Disk {
    /// The disk after a change: with these texts, and without the files that have none.
    pub fn after(changed: impl IntoIterator<Item = (PathBuf, Option<String>)>) -> Self {
        let texts = changed.into_iter();
        let texts = texts.map(|(file, text)| (file, text.map(Arc::from)));
        Self {
            texts: Mutex::new(texts.collect()),
        }
    }

    pub fn has(&self, file: &Path) -> bool {
        let texts = self.texts.lock().unwrap_or_else(PoisonError::into_inner);
        let known = texts.get(file).map(Option::is_some);
        known.unwrap_or_else(|| file.is_file())
    }

    /// `None` for a file that is not there or no text.
    pub fn text(&self, file: &Path) -> Option<Arc<str>> {
        let mut texts = self.texts.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = texts.get(file) {
            return known.clone();
        }
        let text = std::fs::read_to_string(file).ok().map(Arc::from);
        texts.insert(file.to_path_buf(), text.clone());
        text
    }
}

/// Which files and folders below `root` are symbolic links.
pub(super) struct Links<'r> {
    root: &'r Path,
    known: HashMap<PathBuf, bool>,
}

impl<'r> Links<'r> {
    pub fn new(root: &'r Path) -> Self {
        Self {
            root,
            known: HashMap::new(),
        }
    }

    /// Whether `path` is in the checkout, and no part of it is a link.
    pub fn is_plain(&mut self, path: &Path) -> bool {
        let root = self.root;
        let mut parts = path.ancestors().take_while(|it| it.starts_with(root));
        super::normalize(path).starts_with(root) && parts.all(|it| !self.is_link(it))
    }

    fn is_link(&mut self, part: &Path) -> bool {
        if let Some(known) = self.known.get(part) {
            return *known;
        }
        let is_link = std::fs::symlink_metadata(part).is_ok_and(|it| it.is_symlink());
        self.known.insert(part.to_path_buf(), is_link);
        is_link
    }

    /// `path` without its `..`, unless a link is on the way.
    pub fn resolve(&mut self, path: &Path) -> PathBuf {
        match self.is_plain(path) {
            true => super::normalize(path),
            false => path.to_path_buf(),
        }
    }
}
