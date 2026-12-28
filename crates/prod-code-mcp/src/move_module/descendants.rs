/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Check descendant bindings against the complete filesystem plan before any edits.

use crate::move_item::ownership::{Graph, Owner, normalize};
use crate::move_item::rust_syntax::files_of;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

fn module_dir(owner: &Owner, new_file: &Path, transfers: &[super::plan::Transfer]) -> PathBuf {
    // Shared destination files receive one declaration. If any owning root needs
    // an attribute, that attribute also determines child lookup for the other roots.
    let merged_attribute = transfers
        .iter()
        .find(|t| t.old.identity == owner.identity && t.old.file == owner.file)
        .is_some_and(|transfer| {
            transfers.iter().any(|t| {
                t.parent.file == transfer.parent.file
                    && (t
                        .old
                        .declaration
                        .as_ref()
                        .is_some_and(|(_, d)| d.path.is_some())
                        || t.destination
                            .declaration
                            .as_ref()
                            .is_some_and(|(_, d)| d.path.is_some())
                        || !files_of(
                            &t.parent.module_dir,
                            t.destination.module.segments.last().unwrap(),
                        )
                        .contains(&t.destination.file))
            })
        });
    if new_file.file_name().is_some_and(|n| n == "mod.rs")
        || merged_attribute
        || owner
            .declaration
            .as_ref()
            .is_some_and(|(_, d)| d.path.is_some())
    {
        new_file.parent().unwrap().to_path_buf()
    } else {
        new_file.with_extension("")
    }
}

/// `all` has each declaration in the files of `graph`.
pub(super) fn ensure_preserved(
    root: &Path,
    graph: &Graph,
    all: &[Owner],
    (moves, transfers): (&[(PathBuf, PathBuf)], &[super::plan::Transfer]),
) -> Result<()> {
    let destination = |file: &Path| {
        moves
            .iter()
            .find(|(old, _)| old == file)
            .map(|(_, new)| new)
    };
    let called = |file: &Path| crate::move_module::types::display(root, file);
    for child in all {
        let Some((containing_file, decl)) = &child.declaration else {
            continue;
        };
        if decl.inline.is_some() {
            continue;
        }
        let Some(new_file) = destination(containing_file) else {
            continue;
        };
        anyhow::ensure!(
            !child.cfg_path,
            "moved descendant ownership depends on cfg_attr path configuration; nothing was written"
        );
        // An external descendant also keeps lexical paths whose meaning would change
        // when its parent moves. The whole-file transfer cannot safely leave it behind.
        let expected = destination(&child.file).with_context(|| {
            format!(
                "`mod {}` of {} has its file at {}, outside of what moves, and its paths would mean \
                 something else there. Move that file into the folder of the module first; nothing was \
                 written",
                decl.name,
                called(containing_file),
                called(&child.file)
            )
        })?;
        let parent = graph.parent(child)?;
        // It stays where it is, and gets a new path.
        if *expected == child.file && decl.path.is_some() {
            continue;
        }
        let file_owner = graph
            .nodes
            .iter()
            .find(|n| n.identity == parent.identity && n.file == parent.file && n.scope.start == 0)
            .context("moved file has no lexical root owner")?;
        let new_dir = module_dir(file_owner, new_file, transfers)
            .join(parent.module_dir.strip_prefix(&file_owner.module_dir)?);
        let resolved = if let Some(path) = &decl.path {
            let base = if parent.scope.start == 0 {
                new_file.parent().unwrap()
            } else {
                &new_dir
            };
            normalize(&base.join(path))
        } else {
            let is_folder = child.file.file_name().is_some_and(|n| n == "mod.rs");
            let [file, folder] = files_of(&new_dir, &decl.name);
            if is_folder { folder } else { file }
        };
        anyhow::ensure!(
            resolved == *expected,
            "descendant module path would bind to a different file after moving; nothing was written"
        );
    }
    Ok(())
}
