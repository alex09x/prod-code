/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Cross-check analyzer locations against the Cargo targets that can own a trait method.

use super::types::Reference;
use super::util::{display, position_at, read_caller};
use crate::move_item::ownership::Graph;
use crate::move_item::rust_syntax::{Condition, unwrapped};
use anyhow::{Context, Result, bail};
use ra_ap_syntax::ast::{self, HasAttrs};
use ra_ap_syntax::{AstNode, Edition};
use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

pub(super) type Aliases = BTreeMap<PathBuf, String>;

fn docs(root: &Path, file: &Path, text: &str, name: &str) -> Result<()> {
    let call = format!("{name}(");
    for (index, line) in text.lines().enumerate() {
        let line = line.trim_start();
        if line.contains(&call)
            && (line.starts_with("///") || line.starts_with("//!") || line.starts_with("#[doc"))
        {
            let path = display(root, file);
            bail!(
                "check the documentation call to `{name}` at {path}:{}; nothing was written",
                index + 1
            );
        }
        if line.starts_with("#!") && line.contains("doc") && line.contains("include_str!") {
            let Some(relative) = line.split('"').nth(1) else {
                bail!(
                    "cannot verify included documentation in {}",
                    display(root, file)
                );
            };
            let path = file
                .parent()
                .context("missing source directory")?
                .join(relative);
            let path = path
                .canonicalize()
                .context("cannot verify included documentation")?;
            anyhow::ensure!(
                path.starts_with(root),
                "documentation is outside this checkout"
            );
            let doc = read_caller(&path)?;
            if let Some(index) = doc.lines().position(|it| it.contains(&call)) {
                bail!(
                    "check the documentation call to `{name}` at {}:{}; nothing was written",
                    display(root, &path),
                    index + 1
                );
            }
        }
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Coverage {
    pub aliases: Aliases,
    declarations: BTreeSet<Reference>,
    pub(super) missing: Vec<Reference>,
}

impl Coverage {
    pub async fn resolve(
        self,
        remote: SocketAddr,
        root: &Path,
        name: &str,
        refs: &mut Vec<Reference>,
    ) -> Result<Aliases> {
        for (path, line, col) in self.missing {
            let params = serde_json::json!({
                "textDocument": { "uri": url::Url::from_file_path(&path).ok().map(|u| u.to_string()) },
                "position": { "line": line - 1, "character": col - 1 },
            });
            let found = crate::tools::execute_lsp_query(
                remote,
                root,
                &path,
                "textDocument/definition",
                params,
            )
            .await?;
            let found = match found {
                one @ serde_json::Value::Object(_) => serde_json::json!([one]),
                many => many,
            };
            let locations = super::references::parse_locations(&found)?;
            let place = display(root, &path);
            if locations.is_empty() {
                bail!(
                    "cannot resolve `{name}` at {place}:{line} across Cargo targets; nothing was written"
                );
            }
            if locations.iter().any(|it| self.declarations.contains(it)) {
                anyhow::ensure!(
                    locations.iter().all(|it| self.declarations.contains(it)),
                    "ambiguous call to `{name}` at {place}:{line}; nothing was written"
                );
                refs.push((path, line, col));
            }
        }
        Ok(self.aliases)
    }
}

pub(super) fn check(
    root: &Path,
    file: &Path,
    name: &str,
    at: usize,
    refs: &[Reference],
) -> Result<Coverage> {
    let graph = Graph::load(root, file)?;
    let homes = graph
        .of_file(file)
        .map(|it| &it.identity)
        .collect::<BTreeSet<_>>();
    let mut coverage = Coverage::default();
    let mut seen = BTreeSet::new();
    let known: BTreeSet<_> = refs.iter().cloned().collect();
    for owner in &graph.nodes {
        let path = &owner.file;
        if !seen.insert(path) {
            continue;
        }
        let text = read_caller(path)?;
        docs(root, path, &text, name)?;
        if !text.contains(name) {
            continue;
        }
        let view = unwrapped(&text, owner.edition);
        let place = display(root, path);
        let mut previous = "";
        let tree = view.tree.syntax();
        for token in tree
            .descendants_with_tokens()
            .filter_map(|it| it.into_token())
        {
            if token.kind().is_trivia() {
                continue;
            }
            if token.text() != name {
                previous = match token.text() {
                    "fn" => "fn",
                    "." => ".",
                    "::" => "::",
                    _ => "",
                };
                continue;
            }
            let pos = usize::from(token.text_range().start());
            let (line, col) = position_at(&text, pos)?;
            let location = (path.clone(), line, col);
            if matches!(previous, "." | "::") && !known.contains(&location) {
                coverage.missing.push(location.clone());
            }
            if previous == "fn" {
                if path == file && pos == at {
                    coverage.declarations.insert(location.clone());
                }
                let parent = token.parent().and_then(ast::Name::cast);
                let item = parent
                    .and_then(|it| it.syntax().parent())
                    .and_then(ast::Fn::cast);
                let Some(item) = item else {
                    bail!(
                        "check the declaration of `{name}` inside the macro at {place}:{line} by hand; nothing was written"
                    );
                };
                let scope = item.syntax().ancestors().nth(2);
                if let Some(imp) = scope.and_then(ast::Impl::cast)
                    && imp.trait_().is_some()
                {
                    let conditional = imp
                        .attrs()
                        .chain(item.attrs())
                        .any(|a| a.to_string().contains("cfg"))
                        || view.blocks.iter().any(|(range, _)| range.contains(&pos))
                        || owner.condition != Condition::True;
                    if conditional || !known.contains(&location) {
                        bail!(
                            "cannot verify every build of the implementation of `{name}` at {place}:{line}; nothing was written"
                        );
                    }
                    coverage.declarations.insert(location);
                    if !homes.contains(&owner.identity)
                        && let Some((alias, _)) = graph
                            .libraries_of(owner)
                            .iter()
                            .find(|(_, id)| homes.contains(id))
                    {
                        coverage.aliases.insert(path.clone(), alias.clone());
                    }
                }
            }
            previous = "";
        }
    }
    Ok(coverage)
}

pub(super) fn local_type(text: &str, alias: Option<&String>) -> String {
    let Some(alias) = alias else {
        return text.to_owned();
    };
    let source = format!("type T = {text};");
    let parsed = ra_ap_syntax::SourceFile::parse(&source, Edition::CURRENT);
    let root = parsed.syntax_node();
    let mut result = text.to_owned();
    let paths = root.descendants().filter_map(ast::NameRef::cast);
    let offsets: Vec<_> = paths
        .filter(|it| it.text() == "crate")
        .map(|it| usize::from(it.syntax().text_range().start()) - "type T = ".len())
        .collect();
    for start in offsets.into_iter().rev() {
        result.replace_range(start..start + 5, alias);
    }
    result
}
