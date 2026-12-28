/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::parent::NewParent;
use crate::move_item::{
    ModulePath,
    ownership::{Graph, Owner, filesystem},
    rust_syntax::Declaration,
};
use anyhow::{Context, Result};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

pub(super) struct Transfer {
    pub old: Owner,
    /// Its `mod b;`. There can be one for each kind of build.
    pub declared: Vec<Declaration>,
    pub parent: Owner,
    /// The nearest module around the new place that is there already. Mostly it is the parent.
    pub around: Owner,
    pub destination: Owner,
}

pub(super) struct Plan {
    pub graph: Graph,
    pub from: ModulePath,
    pub to: ModulePath,
    pub transfers: Vec<Transfer>,
    pub moves: Vec<(PathBuf, PathBuf)>,
    /// The parent, when the move makes it.
    pub made: Option<NewParent>,
}

/// Whether the module of a file has the name of its folder.
fn is_in_folder(file: &Path) -> bool {
    file.file_name().is_some_and(|it| it == "mod.rs")
}

/// Each declaration of the module `old`, among all that the crates have. All of them stand in the module
/// `above`.
fn declared(
    all: &[Owner],
    old: &Owner,
    (graph, above): (&Graph, &Owner),
) -> Result<Vec<Declaration>> {
    let same = all
        .iter()
        .filter(|it| it.identity == old.identity && it.file == old.file && it.scope.start == 0);
    let mut found: Vec<Declaration> = Vec::new();
    for it in same {
        let parent = graph.parent(it)?;
        anyhow::ensure!(
            parent.file == above.file && parent.scope.start == above.scope.start,
            "`{}` is declared in more than one place, for different builds; nothing was written",
            old.module.absolute()
        );
        let own = it.declaration.iter().map(|(_, it)| it);
        let own = own.filter(|it| !found.iter().any(|known| known.span == it.span));
        let own: Vec<Declaration> = own.cloned().collect();
        found.extend(own);
    }
    found.sort_by_key(|it| it.span.start);
    Ok(found)
}

impl Plan {
    pub fn new(root: &Path, file: &Path, target: &Path) -> Result<Self> {
        filesystem::no_links(root, file)?;
        filesystem::no_links(root, target)?;
        anyhow::ensure!(
            target.extension().is_some_and(|e| e == "rs"),
            "target is not a Rust module file; nothing was written"
        );
        anyhow::ensure!(
            file.is_file(),
            "{} is no file; nothing was written",
            super::types::display(root, file)
        );
        anyhow::ensure!(!target.exists(), "target module file already exists");
        let graph = Graph::load(root, file)?;
        // Those that declare one module twice say more than the modules.
        let all = graph.nodes.clone();
        let graph = graph.joined().with_macros();
        let sources = graph.owners(file, None)?;
        let from = sources[0].module.clone();
        let name = from
            .segments
            .last()
            .context("the crate root is not a module that can move")?;
        // `src/c/b/mod.rs` is the module `c::b` as well.
        let plain = match is_in_folder(target) {
            true => target.parent().map(|it| it.with_extension("rs")),
            false => None,
        };
        let is_folder = is_in_folder(file) || plain.is_some();
        let target = plain.as_deref().unwrap_or(target);
        anyhow::ensure!(!target.exists(), "target module file already exists");
        let new_file = match is_folder {
            true => target.with_extension("").join("mod.rs"),
            false => target.to_path_buf(),
        };
        filesystem::no_links(root, &new_file)?;
        anyhow::ensure!(!new_file.exists(), "destination module file already exists");
        let dest_target = if graph
            .nodes
            .iter()
            .any(|n| n.file == new_file && n.scope.start == 0)
        {
            new_file.as_path()
        } else {
            target
        };
        let made = NewParent::of(&graph, dest_target, &sources)?;
        let (destinations, parents) = match &made {
            Some(made) => {
                let parents = made.modules.iter().map(|(it, _)| it.clone());
                (made.below(dest_target)?, parents.collect())
            }
            None => graph.destination(dest_target, &sources)?,
        };
        let to = destinations[0].module.clone();
        anyhow::ensure!(
            to.segments.last() == Some(name),
            "the module keeps its name `{name}` when it moves. `code_rename` gives it another one, before \
             the move or after it; nothing was written"
        );
        anyhow::ensure!(
            from.segments != to.segments,
            "the module is there already; nothing was written"
        );
        let above = made.is_none().then(|| parents.first()).flatten();
        if let Some(root_of) = above.filter(|it| it.module.segments.is_empty())
            && !is_in_folder(&new_file)
            && super::parent::is_of_programs(&root_of.module_dir)
        {
            anyhow::bail!(
                "Cargo takes each file of {} for a program of its own. Give {} as the new file; \
                 nothing was written",
                super::types::display(root, &root_of.module_dir),
                super::types::display(root, &new_file.with_extension("").join("mod.rs"))
            );
        }
        let moved_roots: BTreeSet<_> = sources.iter().map(|n| n.identity.clone()).collect();
        let mut transfers = Vec::new();
        for old in sources {
            let mut destination = destinations
                .iter()
                .find(|n| n.identity == old.identity)
                .context("destination Cargo ownership is ambiguous")?
                .clone();
            let parent = if let Some(parent) = parents.iter().find(|p| p.identity == old.identity) {
                parent.clone()
            } else {
                graph.parent(&destination)?
            };
            anyhow::ensure!(
                !parent.module.segments.starts_with(&from.segments),
                "a module cannot move into itself"
            );
            destination.file = new_file.clone();
            let around = made.as_ref().and_then(|it| it.above(&old.identity));
            let around = around.unwrap_or(&parent).clone();
            let above = graph.parent(&old)?;
            transfers.push(Transfer {
                declared: declared(&all, &old, (&graph, &above))?,
                old,
                parent,
                around,
                destination,
            });
        }
        let below = |file: &Path| match is_in_folder(file) {
            true => file.parent().unwrap_or(file).to_path_buf(),
            false => file.with_extension(""),
        };
        let (old_dir, new_dir) = (below(file), below(&new_file));
        let mut moves = vec![(file.to_path_buf(), new_file)];
        if old_dir.exists() {
            anyhow::ensure!(
                !new_dir.exists(),
                "destination module directory already exists"
            );
            for child in filesystem::files(root, &old_dir)? {
                if child != file {
                    moves.push((child.clone(), new_dir.join(child.strip_prefix(&old_dir)?)));
                }
            }
        }
        super::beside::add(root, (&graph, &all), &from.segments, &mut moves)?;
        for (old, new) in &moves {
            filesystem::no_links(root, new)?;
            for owner in graph
                .nodes
                .iter()
                .filter(|n| n.file == *old && n.scope.start == 0)
            {
                anyhow::ensure!(
                    !owner.cfg_path
                        && moved_roots.contains(&owner.identity)
                        && owner.module.segments.starts_with(&from.segments),
                    "{} is a module of something else as well, or `cfg_attr` gives it its path; nothing was \
                     written",
                    super::types::display(root, old)
                );
            }
        }
        graph.ensure_unaliased(root, moves.iter().map(|(old, _)| old.as_path()))?;
        super::descendants::ensure_preserved(root, &graph, &all, (&moves, &transfers))?;
        Ok(Self {
            graph,
            from,
            to,
            transfers,
            moves,
            made,
        })
    }
}
