/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Occurrence-specific Cargo/module ownership used exclusively by Rust moves.

mod apart;
mod destinations;
mod disk;
pub(super) mod features;
mod load;
mod membership;
pub(crate) use membership::same_roots;
pub(crate) mod filesystem;
mod roots;
mod spelling;

use super::{rust_syntax as syntax, types::ModulePath, world::File};
use anyhow::{Context, Result};
use disk::{Disk, Links};
use ra_ap_syntax::Edition;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ops::Range,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

#[derive(Clone, Debug)]
pub(crate) struct Owner {
    pub root: PathBuf,
    pub identity: String,
    pub manifest: PathBuf,
    pub kind: &'static str,
    pub file: PathBuf,
    pub module: ModulePath,
    pub scope: Range<usize>,
    pub module_dir: PathBuf,
    pub declaration: Option<(PathBuf, super::rust_syntax::Declaration)>,
    pub cfg_path: bool,
    pub condition: syntax::Condition,
    /// Its package is no part of the workspace, and nobody checks it with the others.
    pub is_apart: bool,
    pub edition: Edition,
}

/// The modules of one crate, each as the numbers of its files.
type Modules = HashMap<Vec<String>, Vec<usize>>;

/// Files with their crates, as they were parsed.
type Files = HashMap<(PathBuf, String), Option<Arc<File>>>;

/// Those with a sum of their texts as well.
type Drafts = HashMap<(PathBuf, String, u64), Option<Arc<File>>>;

/// The modules of all crates in the checkout, with what is known of their files.
pub(crate) struct Graph {
    pub nodes: Vec<Owner>,
    by_file: HashMap<PathBuf, Vec<usize>>,
    by_module: HashMap<String, Modules>,
    pub disk: Disk,
    /// The files that have been parsed, each as a part of one crate.
    pub(super) files: Mutex<Files>,
    /// Other texts of them, by a sum of each. A move goes through many states of its files.
    pub(super) drafts: Mutex<Drafts>,
    /// What one crate calls another one, and all libraries in the checkout.
    names: spelling::Names,
    libraries: Mutex<HashMap<String, Arc<BTreeMap<String, String>>>>,
}

impl Owner {
    /// Rust resolves path attributes against the file directory at file scope, and
    /// against the lexical module directory inside an inline module.
    pub fn attribute_base(&self) -> &Path {
        if self.scope.start == 0 {
            self.file.parent().expect("module file has a directory")
        } else {
            &self.module_dir
        }
    }
}

pub(crate) fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            _ => out.push(part),
        }
    }
    out
}

/// The most modules that are looked at.
const MOST_MODULES: usize = 50_000;

impl Graph {
    fn of(nodes: Vec<Owner>, disk: Disk) -> Self {
        let mut by_file: HashMap<PathBuf, Vec<usize>> = HashMap::new();
        let mut by_module: HashMap<String, Modules> = HashMap::new();
        for (index, node) in nodes.iter().enumerate() {
            by_file.entry(node.file.clone()).or_default().push(index);
            let of_crate = by_module.entry(node.identity.clone()).or_default();
            let module = node.module.segments.clone();
            of_crate.entry(module).or_default().push(index);
        }
        Self {
            nodes,
            by_file,
            by_module,
            disk,
            files: Mutex::default(),
            drafts: Mutex::default(),
            names: spelling::Names::default(),
            libraries: Mutex::default(),
        }
    }

    /// The modules that `file` has.
    pub fn of_file(&self, file: &Path) -> impl Iterator<Item = &Owner> {
        let own = self.by_file.get(file).into_iter().flatten();
        own.map(|it| &self.nodes[*it])
    }

    /// The module of a crate, once for each place that it has.
    pub fn of_module(&self, identity: &str, module: &[String]) -> impl Iterator<Item = &Owner> {
        let of_crate = self.by_module.get(identity);
        let own = of_crate.and_then(|it| it.get(module));
        own.into_iter().flatten().map(|it| &self.nodes[*it])
    }

    /// The libraries of the checkout by the names that the crate of `owner` has for them.
    pub fn libraries_of(&self, owner: &Owner) -> Arc<BTreeMap<String, String>> {
        let known = || {
            self.libraries
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        };
        if let Some(known) = known().get(&owner.identity) {
            return known.clone();
        }
        let is_library = |it: &&Owner| it.kind == "lib" && it.module.segments.is_empty();
        let others = self.nodes.iter().filter(is_library);
        let own = std::slice::from_ref(owner);
        let named = others
            .filter(|it| it.identity != owner.identity)
            .filter_map(|it| {
                let called = self.caller_spelling(own, std::slice::from_ref(it));
                let name = called.ok()?.strip_prefix("::")?.to_string();
                Some((name, it.identity.clone()))
            });
        let libraries = Arc::new(named.collect::<BTreeMap<_, _>>());
        known().insert(owner.identity.clone(), libraries.clone());
        libraries
    }

    /// Keep linked declarations as ownership evidence without traversing their targets.
    /// A whole-file edit cannot preserve such an alias when its shared source changes.
    pub fn ensure_unaliased<'a>(
        &self,
        root: &Path,
        files: impl IntoIterator<Item = &'a Path>,
    ) -> Result<()> {
        let physical: BTreeSet<_> = files
            .into_iter()
            .filter_map(|p| p.canonicalize().ok())
            .collect();
        let mut links = Links::new(root);
        for file in self.by_file.keys() {
            if links.is_plain(file) {
                continue;
            }
            if filesystem::linked_coverage(root, file)?
                .iter()
                .any(|(target, directory)| {
                    physical
                        .iter()
                        .any(|p| p == target || (*directory && p.starts_with(target)))
                })
            {
                anyhow::bail!(
                    "linked module shares a file affected by this move; link-preserving edits are unsupported; nothing was written"
                );
            }
        }
        Ok(())
    }

    /// The same with one module for each file that a crate declares twice: `mod source;` for one
    /// feature, and `pub mod source;` for the other builds.
    pub fn joined(mut self) -> Self {
        let mut nodes: Vec<Owner> = Vec::with_capacity(self.nodes.len());
        let mut known: HashMap<(String, PathBuf, Vec<String>, usize), usize> = HashMap::new();
        for owner in std::mem::take(&mut self.nodes) {
            let key = (
                owner.identity.clone(),
                owner.file.clone(),
                owner.module.segments.clone(),
                owner.scope.start,
            );
            match known.get(&key) {
                Some(at) if !owner.cfg_path => {
                    nodes[*at].condition = nodes[*at].condition.or(&owner.condition);
                }
                _ => {
                    known.insert(key, nodes.len());
                    nodes.push(owner);
                }
            }
        }
        self.nodes = Vec::new();
        Self::of(nodes, self.disk)
    }

    pub fn parent(&self, owner: &Owner) -> Result<Owner> {
        let (file, decl) = owner
            .declaration
            .as_ref()
            .context("crate root has no parent module")?;
        let mut segments = owner.module.segments.clone();
        segments.pop();
        self.of_module(&owner.identity, &segments)
            .find(|n| {
                n.file == *file && n.scope.start <= decl.span.start && n.scope.end >= decl.span.end
            })
            .cloned()
            .context("module declaration has no known lexical owner")
    }

    pub fn owners(&self, file: &Path, at: Option<usize>) -> Result<Vec<Owner>> {
        let file = normalize(file);
        let mut owners: Vec<_> = self
            .of_file(&file)
            .filter(|n| at.is_none_or(|at| n.scope.start <= at && at <= n.scope.end))
            .cloned()
            .collect();
        if at.is_some() {
            // The innermost occurrence in each Cargo root owns the selected declaration.
            owners.retain(|n| {
                !self.of_file(&file).any(|m| {
                    m.identity == n.identity
                        && m.scope.len() < n.scope.len()
                        && at.is_some_and(|at| m.scope.start <= at && at <= m.scope.end)
                })
            });
        } else {
            owners.retain(|n| n.scope.start == 0);
        }
        anyhow::ensure!(
            !owners.is_empty(),
            "{} has no known Cargo/module owner; nothing was written",
            file.display()
        );
        anyhow::ensure!(
            !owners.iter().any(|n| n.cfg_path),
            "module ownership of {} depends on cfg_attr path configuration; nothing was written",
            file.display()
        );
        let first = &owners[0].module.segments;
        let other = owners.iter().find(|n| &n.module.segments != first);
        anyhow::ensure!(
            other.is_none(),
            "{} is not one module, but {} and {}; nothing was written",
            file.display(),
            owners[0].module.absolute(),
            other.map_or(String::new(), |it| it.module.absolute())
        );
        let roots: BTreeSet<_> = owners.iter().map(|n| &n.identity).collect();
        anyhow::ensure!(
            roots.len() == owners.len(),
            "physical file has multiple occurrences in one Cargo root; nothing was written"
        );
        anyhow::ensure!(
            owners.iter().all(|n| n.edition == owners[0].edition),
            "shared file has incompatible consumer editions; nothing was written"
        );
        Ok(owners)
    }

    /// The modules of a file that only uses something of `homes`, one for each crate that has it. A
    /// path to another crate means the same in all of them: `tests/util.rs` is a test of its own as
    /// well as the `mod util;` of others.
    pub fn users(&self, file: &Path, homes: &[Owner]) -> Result<Vec<Owner>> {
        let known = self.owners(file, None);
        if known.is_ok() {
            return known;
        }
        let file = normalize(file);
        let all = self.of_file(&file).filter(|it| it.scope.start == 0);
        let all: Vec<Owner> = all.cloned().collect();
        let is_other = |it: &Owner| !homes.iter().any(|home| home.identity == it.identity);
        let is_same = |it: &Owner| it.module.segments == all[0].module.segments;
        let crates: BTreeSet<&String> = all.iter().map(|it| &it.identity).collect();
        let is_one = crates.len() == all.len() && all.iter().all(is_same);
        let is_clear = is_one || all.iter().all(is_other);
        let is_even = all.iter().all(|it| it.edition == all[0].edition);
        match !all.is_empty() && is_clear && is_even {
            true => Ok(all),
            false => known,
        }
    }

    /// An existing declaration is identified by its complete resolved path and lexical owner.
    /// Otherwise a new declaration belongs to the source's Cargo roots, never a preferred lib.
    pub fn destination(&self, target: &Path, from: &[Owner]) -> Result<(Vec<Owner>, Vec<Owner>)> {
        if self.of_file(target).any(|n| n.scope.start == 0) {
            let owners = self.owners(target, None)?;
            same_roots(from, &owners)?;
            return Ok((owners, Vec::new()));
        }
        anyhow::ensure!(
            !target.exists(),
            "{} is there, and no `mod` line leads to it. Declare it first, or name another file; \
             nothing was written",
            target.display()
        );
        let mut parents = Vec::new();
        let mut owners = Vec::new();
        let name = target
            .file_stem()
            .and_then(|s| s.to_str())
            .context("target has no Rust module name")?;
        let declaration = format!("mod {name};");
        let edition = from[0].edition;
        let parsed = ra_ap_syntax::SourceFile::parse(&declaration, edition);
        anyhow::ensure!(
            parsed.errors().is_empty()
                && super::rust_syntax::declarations(&declaration, 0..declaration.len(), edition)
                    .len()
                    == 1,
            "target filename is not a valid Rust module identifier; nothing was written"
        );
        for parent in destinations::parents(self, target, from)? {
            let mut owner = parent.clone();
            owner.module.segments.push(name.to_string());
            owner.file = target.to_path_buf();
            owner.scope = 0..0;
            owner.module_dir = target.with_extension("");
            owner.declaration = None;
            parents.push(parent);
            owners.push(owner);
        }
        anyhow::ensure!(
            !owners.iter().any(|n| n.cfg_path),
            "destination module ownership depends on cfg_attr path configuration; nothing was written"
        );
        same_roots(from, &owners)?;
        anyhow::ensure!(
            owners
                .iter()
                .all(|n| n.module.segments == owners[0].module.segments),
            "destination has different module identities across Cargo roots; nothing was written"
        );
        Ok((owners, parents))
    }
}
