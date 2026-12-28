/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Reads the modules of all crates in a checkout.

use super::disk::{Disk, Links};
use super::{Graph, MOST_MODULES, Owner, filesystem, normalize, roots, syntax};
use crate::move_item::types::ModulePath;
use anyhow::{Context, Result};
use ra_ap_syntax::Edition;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

impl Graph {
    pub fn load(root: &Path, file: &Path) -> Result<Self> {
        Self::load_from(Disk::default(), root, file)
    }

    /// The same as the files are on `disk`.
    pub fn load_from(disk: Disk, root: &Path, file: &Path) -> Result<Self> {
        let read = |file: &Path| {
            let text = disk.text(file);
            text.with_context(|| format!("cannot read {}", file.display()))
        };
        let mut links = Links::new(root);
        let mut parsed: HashMap<(PathBuf, Edition), Rc<Vec<crate::move_item::rust_syntax::Part>>> =
            HashMap::new();
        let mut nodes: Vec<Owner> = Vec::new();
        for target in roots::discover(root, file)? {
            let (crate_root, name, identity) = (target.file, target.name, target.identity);
            filesystem::no_links(root, &crate_root)?;
            let text = read(&crate_root)?;
            let edition = syntax::edition(&crate_root);
            let owner = Owner {
                root: crate_root.clone(),
                identity: identity.clone(),
                manifest: target.manifest.clone(),
                kind: target.kind,
                file: crate_root.clone(),
                module: ModulePath {
                    krate: name,
                    segments: Vec::new(),
                },
                scope: 0..text.len(),
                module_dir: crate_root
                    .parent()
                    .context("crate has no directory")?
                    .to_path_buf(),
                declaration: None,
                cfg_path: false,
                condition: syntax::Condition::default(),
                is_apart: target.is_apart,
                edition,
            };
            let mut pending = vec![(owner, BTreeSet::new())];
            while let Some((mut owner, mut ancestors)) = pending.pop() {
                anyhow::ensure!(
                    nodes.len() < MOST_MODULES,
                    "module ownership graph exceeds bounded traversal; nothing was written"
                );
                let key = (owner.file.clone(), owner.scope.start);
                anyhow::ensure!(
                    ancestors.insert(key),
                    "cyclic module declarations; nothing was written"
                );
                if disk.has(&owner.file) && links.is_plain(&owner.file) {
                    let text = read(&owner.file)?;
                    let parts = parsed.entry((owner.file.clone(), edition));
                    let parts = parts.or_insert_with(|| {
                        Rc::new(crate::move_item::rust_syntax::parts(&text, edition))
                    });
                    let parts = parts.clone();
                    let part = parts.iter().find(|it| it.scope == owner.scope);
                    if let Some(part) = part {
                        owner.condition = owner.condition.and(&part.condition);
                    }
                    for decl in part.into_iter().flat_map(|it| &it.declarations) {
                        let mut variants = vec![(
                            decl.path.clone(),
                            owner.cfg_path || decl.unresolvable_path || !decl.cfg_paths.is_empty(),
                        )];
                        for path in &decl.cfg_paths {
                            let candidate = Some(path.clone());
                            if !variants.iter().any(|(p, _)| p == &candidate) {
                                variants.push((candidate, true));
                            }
                        }
                        for (candidate_path, cfg_path) in variants {
                            let mut decl = decl.clone();
                            decl.path = candidate_path;
                            let mut module = owner.module.clone();
                            module.segments.push(decl.name.clone());
                            let child = if let Some(scope) = &decl.inline {
                                Owner {
                                    root: owner.root.clone(),
                                    identity: identity.clone(),
                                    manifest: owner.manifest.clone(),
                                    kind: owner.kind,
                                    condition: owner.condition.and(&decl.condition),
                                    file: owner.file.clone(),
                                    module,
                                    scope: scope.clone(),
                                    module_dir: links.resolve(&decl.path.as_ref().map_or_else(
                                        || owner.module_dir.join(&decl.name),
                                        |path| owner.attribute_base().join(path),
                                    )),
                                    declaration: Some((owner.file.clone(), decl)),
                                    cfg_path,
                                    is_apart: owner.is_apart,
                                    edition,
                                }
                            } else {
                                let file = if let Some(path) = &decl.path {
                                    // Out-of-line path attributes are relative to the containing file;
                                    // inside an inline module they are relative to that module directory.
                                    owner.attribute_base().join(path)
                                } else {
                                    // `mod r#type;` is in `type.rs`.
                                    let name = decl.name.trim_start_matches("r#");
                                    let ordinary = owner.module_dir.join(format!("{name}.rs"));
                                    let directory = owner.module_dir.join(name).join("mod.rs");
                                    anyhow::ensure!(
                                        !(disk.has(&ordinary) && disk.has(&directory)),
                                        "ambiguous module files for {}; nothing was written",
                                        decl.name
                                    );
                                    if disk.has(&directory) {
                                        directory
                                    } else {
                                        ordinary
                                    }
                                };
                                let file = links.resolve(&file);
                                anyhow::ensure!(
                                    normalize(&file).starts_with(root),
                                    "module path leaves the checkout; nothing was written"
                                );
                                let len = if disk.has(&file) && links.is_plain(&file) {
                                    read(&file)?.len()
                                } else {
                                    0
                                };
                                let module_dir = if decl.path.is_some()
                                    || file.file_name().is_some_and(|n| n == "mod.rs")
                                {
                                    file.parent().unwrap().to_path_buf()
                                } else {
                                    file.with_extension("")
                                };
                                Owner {
                                    root: owner.root.clone(),
                                    identity: identity.clone(),
                                    manifest: owner.manifest.clone(),
                                    kind: owner.kind,
                                    condition: owner.condition.and(&decl.condition),
                                    file,
                                    module,
                                    scope: 0..len,
                                    module_dir,
                                    declaration: Some((owner.file.clone(), decl)),
                                    cfg_path,
                                    is_apart: owner.is_apart,
                                    edition,
                                }
                            };
                            // Do not follow symlinks during graph discovery, including directory cycles.
                            if links.is_plain(&child.file) {
                                pending.push((child, ancestors.clone()));
                            } else {
                                nodes.push(child);
                            }
                        }
                    }
                }
                nodes.push(owner);
            }
        }
        Ok(Self::of(nodes, disk))
    }
}
