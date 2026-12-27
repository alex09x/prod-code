/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::{
    ownership::{Graph, Owner},
    rust_syntax,
    world::{Added, World},
};
use anyhow::Result;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

pub(super) struct ItemPlan {
    pub graph: Graph,
    pub from: Vec<Owner>,
    pub to: Vec<Owner>,
    pub parents: Vec<Owner>,
    pub new_module_parent: Option<PathBuf>,
    pub target_text: String,
    /// The module that the move makes.
    pub added: Vec<Added>,
}

/// The visibility for the module that gets an item from `old` and is new: that of the item as far as
/// others could name the old one. A module in the old one stays private, and so does one of a crate that
/// asks for documentation: the old module goes on showing the item, by the path that others have. Who
/// has what is private to the old module can name one beside it as well, and nobody names that of a method.
fn new_visibility(
    graph: &Graph,
    (old, new): (&Owner, &Owner),
    (item, is_method): (Option<&str>, bool),
) -> Option<String> {
    let world = World::new(graph, BTreeMap::new(), &[]);
    let open = world.open_modules(&old.identity);
    let above = new.module.segments.split_last().map(|(_, above)| above);
    let is_below = above == Some(old.module.segments.as_slice());
    let is_near = above.is_some_and(|it| old.module.segments.starts_with(it));
    if is_method || (is_near && item.is_none()) {
        return None;
    }
    if item == Some("pub") && old.kind == "lib" && open.contains(&old.module.segments) {
        if is_below {
            return None;
        }
        if !old.wants_documentation() {
            return Some("pub".to_string());
        }
    }
    // All of the crate can name what is private to its root.
    (new.module.segments.len() > 1).then(|| "pub(crate)".to_string())
}

/// The conditions of the module `old` that the one above a new module does not have. `mod x;` gets
/// them, and all of the new file is there for the same builds as the old one.
fn new_conditions(world: &World, old: &Owner, above: Option<&Owner>) -> Vec<String> {
    let conditions = |owner: &Owner| {
        let places = world.places(&owner.identity, &owner.module.segments);
        let own = places.iter().find(|it| it.file.owner.file == owner.file);
        own.map_or(Vec::new(), |it| world.conditions_of(it))
    };
    let known = above.map_or(Vec::new(), conditions);
    let mut own = conditions(old);
    own.retain(|it| rust_syntax::is_known(it) && !known.contains(it));
    rust_syntax::without_implied(own, &known)
}

impl ItemPlan {
    pub fn source(root: &Path, file: &Path, target: &Path) -> Result<String> {
        use anyhow::Context;
        anyhow::ensure!(
            target.extension().is_some_and(|e| e == "rs"),
            "{} is not a Rust source file",
            super::item::display(root, target)
        );
        super::ownership::filesystem::no_links(root, file)?;
        super::ownership::filesystem::no_links(root, target)?;
        std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))
    }

    /// The changed files for the check, when the move may write them.
    pub fn edits(
        &self,
        root: &Path,
        texts: &BTreeMap<PathBuf, String>,
    ) -> Result<Vec<(PathBuf, String)>> {
        for path in texts.keys() {
            super::ownership::filesystem::no_links(root, path)?;
        }
        self.graph
            .ensure_unaliased(root, texts.keys().map(PathBuf::as_path))?;
        let checked = texts.iter().filter(|(path, _)| self.is_checked(path));
        Ok(checked.map(|(p, t)| (p.clone(), t.clone())).collect())
    }

    /// Whether the compiler can look at the file with the others: a README is none, and neither is a
    /// crate with a workspace of its own.
    pub fn is_checked(&self, file: &Path) -> bool {
        let mut nodes = self.graph.of_file(file);
        file.extension().is_some_and(|it| it == "rs") && nodes.all(|it| !it.is_apart)
    }

    /// The roots of the crates that have one of the changed files.
    pub fn roots(&self, texts: &BTreeMap<PathBuf, String>) -> Vec<PathBuf> {
        let nodes = self.graph.nodes.iter();
        let changed = nodes.filter(|it| texts.contains_key(&it.file) && !it.is_apart);
        let roots = self.from.iter().chain(changed).map(|it| it.root.clone());
        roots.collect()
    }

    pub fn new(
        root: &Path,
        file: &Path,
        target: &Path,
        line: u32,
        col: u32,
        text: &str,
    ) -> Result<Self> {
        let graph = Graph::load(root, file)?.joined();
        graph.ensure_unaliased(root, [file, target])?;
        let from = graph.owners(file, crate::signature::offset_of(text, line, col))?;
        // Where the item is, its own condition holds as well.
        let at = crate::signature::offset_of(text, line, col).unwrap_or(0);
        let own = rust_syntax::condition_at(text, at, from[0].edition);
        let asked = from.iter().cloned().map(|mut it| {
            it.condition = it.condition.and(&own);
            it
        });
        let asked: Vec<Owner> = asked.collect();
        let (mut to, parents) = graph.destination(target, &asked)?;
        // A helper of all tests is one of the test that the item leaves.
        to.sort_by_key(|it| it.identity != from[0].identity);
        let new_module_parent = if target.exists() {
            None
        } else {
            parents
                .first()
                .map(|p| p.file.clone())
                .or_else(|| to[0].declaration.as_ref().map(|(p, _)| p.clone()))
        };
        let target_text = if target.exists() {
            rust_syntax::read(target)?
        } else {
            // The code goes on standing under the same notice.
            super::preamble::notice(text).unwrap_or_default()
        };
        let added = match new_module_parent {
            Some(_) => {
                let edition = from[0].edition;
                let own = rust_syntax::visibility_at(text, (line, col), edition);
                let is_method = rust_syntax::is_in_impl(text, (line, col), edition);
                let both = (&from[0], &to[0]);
                let visibility = new_visibility(&graph, both, (own.as_deref(), is_method));
                let world = World::new(&graph, BTreeMap::new(), &[]);
                let conditions = new_conditions(&world, &from[0], parents.first());
                for it in &mut to {
                    it.condition = it.condition.and(&rust_syntax::condition_of(&conditions));
                }
                let added = to.iter().map(|it| Added {
                    owner: it.clone(),
                    visibility: visibility.clone(),
                    conditions: conditions.clone(),
                });
                added.collect()
            }
            None => Vec::new(),
        };
        Ok(Self {
            graph,
            from,
            to,
            parents,
            new_module_parent,
            target_text,
            added,
        })
    }

    /// Declares the new module in the files above it, behind the `macros` that its code has by their
    /// places.
    pub fn declare(
        &self,
        rewritten: &mut BTreeMap<PathBuf, String>,
        target: &Path,
        macros: &[String],
    ) -> Result<()> {
        let visibility = self.added.first().and_then(|it| it.visibility.as_deref());
        let visibility = visibility.map_or(String::new(), |it| format!("{it} "));
        let conditions = self.added.iter().take(1).flat_map(|it| &it.conditions);
        let conditions: String = conditions.map(|it| format!("{it}\n")).collect();
        let module_name = target.file_stem().unwrap_or_default().to_string_lossy();
        let mut attributes = BTreeMap::new();
        for owner in &self.parents {
            if target.parent() != Some(owner.module_dir.as_path()) {
                let literal =
                    super::ownership::filesystem::path_literal(owner.attribute_base(), target)?;
                let key = (owner.file.clone(), owner.scope.start);
                if let Some(previous) = attributes.insert(key, literal.clone()) {
                    anyhow::ensure!(
                        previous == literal,
                        "shared target has incompatible path attributes; nothing was written"
                    );
                }
            }
        }
        let mut declared = BTreeSet::new();
        for owner in &self.parents {
            if !declared.insert((owner.file.clone(), owner.scope.start)) {
                continue;
            }
            let mut text = rewritten
                .get(&owner.file)
                .cloned()
                .unwrap_or(rust_syntax::read(&owner.file)?);
            if owner.scope.start == 0 {
                text = super::module::declare_module_behind(
                    &text,
                    &module_name,
                    &visibility,
                    macros,
                    owner.edition,
                );
                let path = attributes.get(&(owner.file.clone(), owner.scope.start));
                let path = path.map_or(String::new(), |it| format!("#[path={it}]\n"));
                let mut lines = format!("{conditions}{path}");
                if text.contains("\r\n") {
                    lines = lines.replace("\r\n", "\n").replace('\n', "\r\n");
                }
                if !lines.is_empty() {
                    let scope = 0..text.len();
                    let decl = super::rust_syntax::declarations(&text, scope, owner.edition)
                        .into_iter()
                        .find(|d| d.name == module_name)
                        .unwrap();
                    text.insert_str(decl.span.start, &lines);
                }
            } else {
                let scope = self.graph.scope_in(owner, &text)?;
                text.insert_str(
                    scope.end - 1,
                    &format!(
                        "\n{conditions}{}{visibility}mod {module_name};\n",
                        attributes
                            .get(&(owner.file.clone(), owner.scope.start))
                            .map(|literal| format!("#[path={literal}]\n"))
                            .unwrap_or_default()
                    ),
                );
            }
            rewritten.insert(owner.file.clone(), text);
        }
        Ok(())
    }
}
