/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Files outside of the folder of the module that belong to it: `#[path = "b_tests.rs"] mod tests;`.

use super::plan::Plan;
use crate::move_item::ownership::{Graph, Owner, filesystem::path_literal, normalize};
use crate::move_item::rust_syntax::{active_path_literals, unwrapped};
use anyhow::Result;
use ra_ap_syntax::{AstNode, Edition, ast};
use std::ops::Range;
use std::path::{Path, PathBuf};

type Moves = Vec<(PathBuf, PathBuf)>;

/// Adds those to the `moves` that nobody but the module has. One that the path finds beside the file of
/// the module goes along, and one from another folder stays there: it moves to its own place.
pub(super) fn add(
    root: &Path,
    (graph, all): (&Graph, &[Owner]),
    module: &[String],
    moves: &mut Moves,
) -> Result<()> {
    loop {
        let mut more: Moves = Vec::new();
        for child in all {
            let Some((file, decl)) = &child.declaration else {
                continue;
            };
            let place = |file: &Path| {
                let mut known = moves.iter().chain(&more);
                known
                    .find(|(old, _)| old == file)
                    .map(|(_, new)| new.clone())
            };
            let is_own = graph
                .of_file(&child.file)
                .all(|it| it.module.segments.starts_with(module));
            let is_file = decl.inline.is_none() && child.file.is_file() && !child.cfg_path;
            if !is_file || !is_own || place(&child.file).is_some() {
                continue;
            }
            let Some(new) =
                place(file).filter(|_| graph.parent(child).is_ok_and(|it| it.scope.start == 0))
            else {
                continue;
            };
            let (Some(old_folder), Some(new_folder)) = (file.parent(), new.parent()) else {
                continue;
            };
            let is_below = child.file.strip_prefix(old_folder).ok();
            let target = match is_below.filter(|_| old_folder != new_folder) {
                Some(below) => new_folder.join(below),
                None => child.file.clone(),
            };
            anyhow::ensure!(
                target == child.file || !target.exists(),
                "{} belongs to the module, and {} is there already; nothing was written",
                super::types::display(root, &child.file),
                super::types::display(root, &target)
            );
            more.push((child.file.clone(), target));
        }
        if more.is_empty() {
            return Ok(());
        }
        moves.extend(more);
    }
}

/// The `text` of the file `old`, which becomes `new`, with its `#[path = ".."]` leading to the same files.
pub(super) fn repathed(
    plan: &Plan,
    text: String,
    (old, new): (&Path, &Path),
    edition: Edition,
) -> Result<String> {
    let (Some(old), Some(new)) = (old.parent(), new.parent()) else {
        return Ok(text);
    };
    let tree = unwrapped(&text, edition).tree;
    let modules = tree.syntax().children().filter_map(ast::Module::cast);
    let modules = modules.filter(|it| it.item_list().is_none());
    let attributes = modules.flat_map(|it| {
        let own = it.syntax().children().filter_map(ast::Attr::cast);
        own.collect::<Vec<_>>()
    });
    let spans: Vec<Range<usize>> = attributes.flat_map(active_path_literals).collect();
    let mut out = text.clone();
    for span in spans.into_iter().rev() {
        let Ok(path) = serde_json::from_str::<String>(&text[span.clone()]) else {
            continue;
        };
        let file = normalize(&old.join(&path));
        let place = plan.moves.iter().find(|(it, _)| *it == file);
        let target = place.map_or(&file, |(_, new)| new);
        if normalize(&new.join(&path)) != *target {
            out.replace_range(span, &path_literal(new, target)?);
        }
    }
    Ok(out)
}
