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
use anyhow::{Context, Result};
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
    /// The checkout after the move, when files go along.
    pub later: Option<Later>,
}

/// The checkout with some files at other places.
pub(super) struct Later {
    pub graph: Graph,
    /// Where each of them was, by its new place.
    pub moved: BTreeMap<PathBuf, PathBuf>,
}

/// The visibility for the module that gets an item from `old` and is new: that of the item as far as
/// others could name the old one. A module in the old one stays private, and so does one of a crate that
/// asks for documentation: the old module goes on showing the item, by the path that others have. Who
/// has what is private to the old module can name one beside it as well, and nobody names that of a method.
pub(crate) fn new_visibility(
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

/// The conditions of the module `old`, and those `around` something in it, that the module `above` its
/// new place does not have. `mod x;` gets them, and all of the new file is there for the same builds as
/// the old one. The macro that asks for something no line can say comes along, and so do the other
/// attributes that those `around` it write.
pub(crate) fn conditions_beyond(
    graph: &Graph,
    (old, around): (&Owner, &[String]),
    above: Option<&Owner>,
) -> (Vec<String>, Option<String>, Vec<String>) {
    let world = World::new(graph, BTreeMap::new(), &[]);
    let conditions_of = |owner: &Owner| {
        let places = world.places(&owner.identity, &owner.module.segments);
        let mut places = places.into_iter();
        let place = places.find(|it| it.file.owner.file == owner.file);
        place.map_or(Vec::new(), |it| world.conditions_of(&it))
    };
    let known = above.map_or(Vec::new(), conditions_of);
    let krate = old.identity.as_str();
    let unknown = around.iter().filter(|it| !rust_syntax::is_known(it));
    let dress = unknown.filter_map(|it| graph.handing(krate, it));
    let dress: Vec<String> = dress.flat_map(|it| it.dress.clone()).collect();
    let own = graph.told(krate, around.to_vec()).into_iter();
    let mut seen = BTreeSet::new();
    let own = own
        .chain(conditions_of(old))
        .filter(|it| seen.insert(it.clone()));
    let mut own: Vec<String> = own.filter(|it| !known.contains(it)).collect();
    let unknown = own.iter().find(|it| !rust_syntax::is_known(it));
    let unknown = unknown.map(|it| rust_syntax::macro_of(it));
    own.retain(|it| rust_syntax::is_known(it));
    (rust_syntax::without_implied(own, &known), unknown, dress)
}

impl ItemPlan {
    /// The checkout as it was before the move.
    pub fn before(&self) -> World<'_> {
        World::new(&self.graph, BTreeMap::new(), &[])
    }

    /// The checkout as the move leaves it, with these texts.
    pub fn after(&self, texts: &BTreeMap<PathBuf, String>) -> World<'_> {
        World::new(self.graph_after(), texts.clone(), &self.added)
    }

    pub fn graph_after(&self) -> &Graph {
        self.later.as_ref().map_or(&self.graph, |it| &it.graph)
    }

    /// Where a file was before the move.
    pub fn was_at<'p>(&'p self, file: &'p Path) -> &'p Path {
        let was = self.later.as_ref().and_then(|it| it.moved.get(file));
        was.map_or(file, PathBuf::as_path)
    }

    /// What a module in the file, by its new place, was called before the move.
    pub fn was_module(&self, file: &Path, module: &[String]) -> Vec<String> {
        let top = |graph: &Graph, file: &Path| {
            let own = graph.of_file(file).find(|it| it.scope.start == 0)?;
            Some(own.module.segments.clone())
        };
        let was = top(&self.graph, self.was_at(file));
        match was.zip(top(self.graph_after(), file)) {
            Some((was, is)) if module.starts_with(&is) => [&was, &module[is.len()..]].concat(),
            _ => module.to_vec(),
        }
    }

    /// Whether the file, by its new place, is a part of the module that moves.
    pub fn is_moved(&self, file: &Path) -> bool {
        let mut later = self.later.iter();
        later.any(|it| it.moved.contains_key(file))
    }

    /// The files that go along: the new place of each, and the one that it had.
    pub fn moved(&self) -> Vec<(PathBuf, PathBuf)> {
        let moved = self.later.iter().flat_map(|it| &it.moved);
        moved.map(|(new, old)| (new.clone(), old.clone())).collect()
    }

    pub fn source(root: &Path, file: &Path, target: &Path) -> Result<String> {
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
        self.graph_after()
            .ensure_unaliased(root, texts.keys().map(PathBuf::as_path))?;
        let checked = texts.iter().filter(|(path, _)| self.is_checked(path));
        Ok(checked.map(|(p, t)| (p.clone(), t.clone())).collect())
    }

    /// Whether the compiler can look at the file with the others: a README is none, and neither is a
    /// crate with a workspace of its own.
    pub fn is_checked(&self, file: &Path) -> bool {
        let mut nodes = self.graph_after().of_file(file);
        file.extension().is_some_and(|it| it == "rs") && nodes.all(|it| !it.is_apart)
    }

    /// The roots of the crates that have one of the changed files.
    pub fn roots(&self, texts: &BTreeMap<PathBuf, String>) -> Vec<PathBuf> {
        let nodes = self.graph_after().nodes.iter();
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
        let graph = Graph::load(root, file)?.joined().with_macros();
        graph.ensure_unaliased(root, [file, target])?;
        let from = graph.owners(file, crate::signature::offset_of(text, line, col))?;
        // Where the item is, its own condition holds as well.
        let at = crate::signature::offset_of(text, line, col).unwrap_or(0);
        let own = rust_syntax::condition_at(text, at, from[0].edition);
        let own = own.and(&graph.said_at(&from[0], (text, at)));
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
                let old = (&from[0], &[][..]);
                let (conditions, ..) = conditions_beyond(&graph, old, parents.first());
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
            later: None,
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
        let name = self.to[0].module.segments.last();
        let module_name = name.context("the crate has no `mod` line")?;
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
                let path = attributes.get(&(owner.file.clone(), owner.scope.start));
                let path = path.map_or(String::new(), |it| format!("#[path={it}]\n"));
                let lines = format!("{conditions}{path}{visibility}mod {module_name};");
                let edition = owner.edition;
                text = super::module::declare_lines_behind(&text, &lines, macros, edition);
            } else {
                let scope = self.graph.scope_in(owner, &text)?;
                let path = attributes.get(&(owner.file.clone(), owner.scope.start));
                let path = path.map_or(String::new(), |it| format!("#[path={it}]\n"));
                let lines = format!("{conditions}{path}{visibility}mod {module_name};\n");
                text = super::module::declare_in_braces(&text, scope, &lines);
            }
            rewritten.insert(owner.file.clone(), text);
        }
        Ok(())
    }
}
