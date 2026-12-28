/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A parent that nobody has declared yet: `src/x.rs` for a module that goes to `src/x/b.rs`.

use crate::move_item::ownership::{Graph, Owner};
use crate::move_item::rust_syntax::module_name;
use anyhow::{Context, Result};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub(super) struct NewParent {
    pub file: PathBuf,
    /// The module in each crate, and the one that declares it.
    pub modules: Vec<(Owner, Owner)>,
}

/// Whether each file in the folder is a program of its own.
pub(super) fn is_of_programs(folder: &Path) -> bool {
    let name = folder.file_name().and_then(|it| it.to_str());
    let above = folder.parent();
    let is_package = |it: Option<&Path>| it.is_some_and(|it| it.join("Cargo.toml").is_file());
    let key = match name {
        Some("bin") if is_package(above.and_then(Path::parent)) => "autobins",
        Some("tests") if is_package(above) => "autotests",
        Some("examples") if is_package(above) => "autoexamples",
        Some("benches") if is_package(above) => "autobenches",
        _ => return false,
    };
    let mut around = folder.ancestors().skip(1);
    let manifest = around.find_map(|it| std::fs::read_to_string(it.join("Cargo.toml")).ok());
    let plain: String = manifest.unwrap_or_default().split_whitespace().collect();
    !plain.contains(&format!("{key}=false"))
}

impl NewParent {
    /// `None` when somebody has the module above `target`, or nobody has the one above that.
    pub fn of(graph: &Graph, target: &Path, sources: &[Owner]) -> Result<Option<Self>> {
        let folder = target.parent().context("the target has no folder")?;
        let crates: BTreeSet<&str> = sources.iter().map(|it| it.identity.as_str()).collect();
        let own = graph
            .nodes
            .iter()
            .filter(|it| crates.contains(it.identity.as_str()));
        let folders: BTreeSet<&Path> = own.map(|it| it.module_dir.as_path()).collect();
        let (beside, inside) = (folder.with_extension("rs"), folder.join("mod.rs"));
        let is_there = folders.contains(folder) || beside.exists() || inside.exists();
        let above = folder.parent().filter(|it| folders.contains(it));
        let Some(above) = above.filter(|_| !is_there) else {
            return Ok(None);
        };
        let (mut owners, parents) = graph.destination(&beside, sources)?;
        // `tests/x.rs` would be one more test.
        let is_root = |it: &Owner| it.module.segments.is_empty();
        let is_program = parents.iter().any(is_root) && is_of_programs(above);
        let file = if is_program { inside } else { beside };
        for it in &mut owners {
            it.file = file.clone();
        }
        Ok(Some(Self {
            file,
            modules: owners.into_iter().zip(parents).collect(),
        }))
    }

    /// The module of the file `target` below it, once for each crate.
    pub fn below(&self, target: &Path) -> Result<Vec<Owner>> {
        let stem = target.file_stem().and_then(|it| it.to_str());
        let all = self.modules.iter().map(|(own, _)| {
            let name = stem.and_then(|it| module_name(it, own.edition));
            let name = name.context(
                "target filename is not a valid Rust module identifier; nothing was written",
            )?;
            let mut below = own.clone();
            below.module.segments.push(name);
            below.file = target.to_path_buf();
            below.module_dir = target.with_extension("");
            Ok(below)
        });
        all.collect()
    }

    /// The module that declares the one of this crate.
    pub fn above(&self, identity: &str) -> Option<&Owner> {
        let mut all = self.modules.iter();
        all.find(|(own, _)| own.identity == identity)
            .map(|(_, above)| above)
    }
}
