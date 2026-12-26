/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a `WorkspaceEdit` makes of the checkout, worked out in memory.

use std::path::{Path, PathBuf};

use anyhow::Result;

use super::edits::{apply_text_edits, text_for_edit};
use super::engine::files_under;
use super::ops::{MultiOp, multi_operations};

/// The files after an edit that was not written.
#[derive(Debug, Default)]
pub(crate) struct Planned {
    /// Each file with its proposed text, in the order in which the edit first names it.
    pub texts: Vec<(PathBuf, String)>,
    /// Whether files are created, moved or deleted.
    pub moves_files: bool,
    /// The new path of each file that moves, with the one that it has on disk.
    pub moved: Vec<(PathBuf, PathBuf)>,
    /// The paths that the edit removed.
    gone: Vec<PathBuf>,
}

/// [`super::planned_texts`], and which files moved.
pub(crate) fn planned(root: &Path, edit: &serde_json::Value) -> Result<Planned> {
    planned_across(&[root], edit)
}

pub(super) fn planned_across(roots: &[&Path], edit: &serde_json::Value) -> Result<Planned> {
    let real = |root: &&Path| std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let roots: Vec<PathBuf> = roots.iter().map(real).collect();
    let mut planned = Planned::default();
    for op in multi_operations(&roots, edit)? {
        match op {
            MultiOp::Text { root, rel, edits } => {
                let file = root.join(&rel);
                let text = apply_text_edits(&planned.current(&file)?, &edits)?;
                planned.set(file, text);
            }
            MultiOp::Create { root, rel, .. } => {
                planned.moves_files = true;
                let file = root.join(&rel);
                let text = planned.current(&file)?;
                planned.set(file, text);
            }
            MultiOp::Rename {
                from_root,
                from_rel,
                to_root,
                to_rel,
                ..
            } => {
                planned.moves_files = true;
                let (from, to) = (from_root.join(&from_rel), to_root.join(&to_rel));
                if from.is_dir() {
                    planned.move_folder(&from, &to)?;
                } else {
                    let text = planned.current(&from)?;
                    planned.move_file(&from, to, Some(text));
                }
            }
            MultiOp::Delete { root, rel, .. } => {
                planned.moves_files = true;
                let file = root.join(&rel);
                planned.texts.retain(|(p, _)| !p.starts_with(&file));
                planned.moved.retain(|(p, _)| !p.starts_with(&file));
                planned.gone.push(file);
            }
        }
    }
    Ok(planned)
}

/// Whether a check needs the text of `file`, which moves with its folder: the sources of Rust are
/// compiled from their new places. No server moves a folder of another language.
fn is_checked(file: &Path) -> bool {
    file.extension().is_some_and(|ext| ext == "rs")
}

impl Planned {
    fn current(&self, file: &Path) -> Result<String> {
        if let Some((_, text)) = self.texts.iter().find(|(p, _)| p == file) {
            return Ok(text.clone());
        }
        // It moved with its folder.
        if let Some((_, first)) = self.moved.iter().find(|(p, _)| p == file) {
            return Ok(text_for_edit(first)?.1);
        }
        if self.gone.iter().any(|p| file.starts_with(p)) {
            return Ok(String::new());
        }
        Ok(text_for_edit(file)?.1)
    }

    fn set(&mut self, file: PathBuf, text: String) {
        self.gone.retain(|p| *p != file);
        match self.texts.iter_mut().find(|(p, _)| *p == file) {
            Some((_, slot)) => *slot = text,
            None => self.texts.push((file, text)),
        }
    }

    /// `text` is `None` for a file that no check reads and no edit changes.
    fn move_file(&mut self, from: &Path, to: PathBuf, text: Option<String>) {
        self.texts.retain(|(p, _)| p != from);
        let first = match self.moved.iter().position(|(p, _)| p == from) {
            Some(at) => self.moved.remove(at).1,
            None => from.to_path_buf(),
        };
        self.gone.push(from.to_path_buf());
        self.moved.push((to.clone(), first));
        if let Some(text) = text {
            self.set(to, text);
        }
    }

    /// A module takes the folder with its submodules along when it is renamed.
    fn move_folder(&mut self, from: &Path, to: &Path) -> Result<()> {
        let mut files: Vec<PathBuf> = files_under(from).into_iter().map(PathBuf::from).collect();
        // One that the edit has put there.
        let texts = self.texts.iter().map(|(p, _)| p);
        let new = texts.chain(self.moved.iter().map(|(p, _)| p));
        files.extend(new.filter_map(|p| Some(p.strip_prefix(from).ok()?.to_path_buf())));
        files.sort();
        files.dedup();
        for below in files {
            let file = from.join(&below);
            let is_edited = self.texts.iter().any(|(p, _)| *p == file);
            let is_new = is_edited || self.moved.iter().any(|(p, _)| *p == file);
            if !is_new && self.gone.iter().any(|p| file.starts_with(p)) {
                continue;
            }
            let text = match is_edited {
                true => Some(self.current(&file)?),
                // One that is no UTF-8 text only moves along.
                false => is_checked(&file)
                    .then(|| self.current(&file).ok())
                    .flatten(),
            };
            self.move_file(&file, to.join(&below), text);
        }
        self.gone.push(from.to_path_buf());
        Ok(())
    }
}
