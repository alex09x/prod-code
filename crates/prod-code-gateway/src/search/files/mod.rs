/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! File retrieval lives on the worker. A request never asks the client for
//! snippets, a local parser, Git history or an embedding service.
mod cache;
mod fast;
mod helper;
mod lex;
mod names;
mod ranking;
mod rerank;
mod syntax;

pub(crate) use cache::Cache;
pub use helper::parser_helper;

use super::{
    FileEntry, Indexed, SearchIndexes, WorkspaceIndex, collect::canonical_root, declarations_in,
    parser::language_of,
};
use anyhow::{Result, ensure};
use prod_code_protocol::{SearchRequest, SearchResponse};
use serde_json::{Value, json};
use std::{collections::HashMap, path::Path, time::Instant};
use syntax::Parsed;

struct Snapshot {
    docs: HashMap<String, String>,
    terms: fast::Index,
    text: lex::Lex,
    edges: Vec<Vec<(usize, f64)>>,
    declarations: WorkspaceIndex,
    fallback: usize,
}

impl Snapshot {
    fn build(items: Vec<(String, String)>, parsed: &HashMap<String, Parsed>) -> Result<Self> {
        let terms = fast::Index::build(&items);
        let syntax: Vec<_> = items.iter().map(|(p, _)| &parsed[p]).collect();
        let fallback = syntax.iter().filter(|v| v.fallback).count();
        let edges = syntax::edges(&syntax);
        let names = items
            .iter()
            .zip(syntax.iter())
            .map(|((path, _), p)| {
                // Keep document headings and configuration keys in the full-text channel.
                match tree_sitter_language_pack::detect_language_from_path(path) {
                    Some(
                        "markdown" | "markdown_inline" | "json" | "json5" | "toml" | "yaml" | "xml"
                        | "html" | "css" | "ini" | "csv",
                    ) => String::new(),
                    _ => p.names.join(" "),
                }
            })
            .collect::<Vec<_>>();
        let text = lex::Lex::build(&items, &names)?;
        let mut declarations = WorkspaceIndex::default();
        for (path, body) in &items {
            if language_of(path).is_none() {
                continue;
            }
            let decls = declarations_in(path, body)
                .into_iter()
                .map(Indexed::new)
                .collect();
            declarations.files.insert(
                path.clone(),
                FileEntry {
                    stamp: (body.len() as u64, 0),
                    generation: 0,
                    decls,
                },
            );
        }
        declarations.rebuild_graph();
        Ok(Self {
            docs: items.into_iter().collect(),
            terms,
            text,
            edges,
            declarations,
            fallback,
        })
    }
}

fn context(query: &str) -> Result<Value> {
    ensure!(
        query.len() <= 64 * 1024,
        "file search accepts at most 64 KiB of query text"
    );
    let context = serde_json::from_str::<Value>(query)
        .ok()
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({"intent":query}));
    if let Some(paths) = context
        .get("implementation_files")
        .and_then(Value::as_array)
    {
        ensure!(paths.len() <= 32, "supply at most 32 implementation files");
    }
    Ok(context)
}

pub(super) fn run(
    indexes: &SearchIndexes,
    workspace: &Path,
    req: &SearchRequest,
    limit: usize,
    scope: Option<&str>,
    started: Instant,
) -> SearchResponse {
    let mut resp = SearchResponse {
        server_workspace_root: workspace.to_string_lossy().into_owned(),
        hits: vec![],
        indexed_files: 0,
        indexed_declarations: 0,
        took_ms: 0,
        error: None,
        dense: None,
        graph_fused: Some(true),
        skipped_languages: vec![],
        file_search_notes: Some(Vec::new()),
    };
    let root = canonical_root(workspace);
    let result = context(&req.query).and_then(|q| {
        indexes.files.entry(&root).read(&root, scope, |snapshot| {
            resp.indexed_files = snapshot.docs.len();
            resp.indexed_declarations = snapshot.declarations.len();
            if snapshot.fallback > 0 {
                resp.file_search_notes = Some(vec![format!(
                    "Text and path only for {} file(s) without a syntax tree.",
                    snapshot.fallback
                )]);
            }
            resp.hits = snapshot.rank(&req.query, &q, limit)?;
            Ok(())
        })
    });
    if let Err(e) = result {
        resp.error = Some(format!("file search: {e}"));
    }
    resp.took_ms = started.elapsed().as_millis() as u64;
    resp
}
#[cfg(test)]
mod tests;
