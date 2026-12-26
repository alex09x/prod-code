/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::across_projects::{names_word, read_name_scan_text};
pub(crate) use super::declared_at::declared_at;
use super::declared_at::{code_declarations, is_cargo_target_root, names_item};
use super::nested_projects::{MAX_SCANNED_FILES, source_files};
use super::types::SymbolHit;
use crate::tools::execute_lsp_query;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use url::Url;

#[allow(unused_imports)]
pub(crate) use super::bare_members::{
    UNINDEXED_MEMBERS_BUDGET, collect_unqualified_members, unindexed_members,
};

/// The most declarations of a name the index lacks that an answer names.
pub(crate) const MAX_UNINDEXED_DECLARATIONS: usize = 3;

/// How long unindexed declaration scanning can spend before returning.
pub(crate) const UNINDEXED_DECLARATION_BUDGET: std::time::Duration =
    std::time::Duration::from_secs(10);

fn is_declaration_scan_document(path: &Path) -> bool {
    matches!(
        crate::sync::engine_for_file(path),
        Some("markdown" | "toml" | "json" | "jsonc" | "yaml")
    )
}

fn prioritized_source_files(
    root: &Path,
    include_rust: bool,
    limit: usize,
) -> Vec<std::path::PathBuf> {
    let eligible = |path: &std::path::PathBuf| {
        crate::sync::engine_for_file(path).is_some_and(|engine| include_rust || engine != "rust")
    };
    let mut source_candidates = source_files(root)
        .filter(|path| eligible(path) && !is_declaration_scan_document(path))
        .take(limit)
        .collect::<Vec<_>>();
    let remaining = limit.saturating_sub(source_candidates.len());
    source_candidates.extend(
        source_files(root)
            .filter(|path| eligible(path) && is_declaration_scan_document(path))
            .take(remaining),
    );
    source_candidates
}

pub(super) fn collect_candidate_files(
    root: &Path,
    hint: Option<&Path>,
    include_rust: bool,
) -> Vec<std::path::PathBuf> {
    let mut candidate_files = Vec::new();
    if let Some(h) = hint {
        let p = if h.is_absolute() {
            h.to_path_buf()
        } else {
            root.join(h)
        };
        if p.is_file() {
            if include_rust || crate::sync::engine_for_file(&p) != Some("rust") {
                candidate_files.push(p);
            }
        } else if p.is_dir() {
            candidate_files.extend(prioritized_source_files(&p, include_rust, 32));
        }
    }
    for path in prioritized_source_files(root, include_rust, MAX_SCANNED_FILES) {
        if !candidate_files.contains(&path) {
            candidate_files.push(path);
        }
    }
    candidate_files
}

/// The first declarations of `name` in the sources of other languages than Rust: its functions
/// and types, or its variables and fields when it has none.
pub(crate) async fn find_unindexed_declarations(
    root: &Path,
    name: &str,
    hint: Option<&Path>,
) -> Vec<SymbolHit> {
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return Vec::new();
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(4);
    let (mut items, mut rest) = (Vec::new(), Vec::new());
    for path in collect_candidate_files(root, hint, false) {
        if tokio::time::Instant::now() >= deadline {
            break;
        }
        let Some(text) = read_name_scan_text(&path) else {
            continue;
        };
        if !names_word(&text, name) {
            continue;
        }
        for (index, col) in code_declarations(&text, &path, name) {
            let is_item = names_item(text.lines().nth(index).unwrap_or(""), col);
            let hits = if is_item { &mut items } else { &mut rest };
            hits.push(SymbolHit {
                path: path.clone(),
                name: name.to_string(),
                kind: "Declaration",
                container: None,
                line: index as u32 + 1,
                col: col as u32 + 1,
            });
            if items.len() >= 10 {
                return items;
            }
        }
    }
    if items.is_empty() {
        rest.truncate(10);
        return rest;
    }
    items
}

/// A declaration as its file, 0-based line and 0-based column.
type Declared = (PathBuf, usize, usize);

/// The declarations of `name` in the first of `files` that there is time for `until`, functions
/// and types before variables and fields.
fn declared_in_files(
    files: impl IntoIterator<Item = PathBuf>,
    name: &str,
    until: tokio::time::Instant,
) -> Vec<Declared> {
    let (mut items, mut rest) = (Vec::new(), Vec::new());
    for path in files {
        if tokio::time::Instant::now() >= until {
            break;
        }
        let Some(text) = read_name_scan_text(&path) else {
            continue;
        };
        if !names_word(&text, name) {
            continue;
        }
        let lines: Vec<&str> = text.lines().collect();
        for (index, col) in code_declarations(&text, &path, name) {
            let is_item = names_item(lines.get(index).unwrap_or(&""), col);
            let declared = if is_item { &mut items } else { &mut rest };
            declared.push((path.clone(), index, col));
        }
    }
    items.extend(rest);
    items
}

/// Resolves declarations of `name` in source files (including Rust) that the language server loads
/// (`!hover.is_null()` at the declaration site) when `workspace/symbol` omits them (#1125).
/// Functions and types come before variables and fields.
pub(crate) async fn find_loaded_unindexed_declarations(
    remote: SocketAddr,
    root: &Path,
    name: &str,
    hint: Option<&Path>,
) -> Vec<SymbolHit> {
    let time = std::time::Duration::from_secs(4);
    find_loaded_within(time, remote, root, name, hint).await
}

/// Half of the `time` is for the files, and the rest for the questions about them.
async fn find_loaded_within(
    time: std::time::Duration,
    remote: SocketAddr,
    root: &Path,
    name: &str,
    hint: Option<&Path>,
) -> Vec<SymbolHit> {
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return Vec::new();
    }
    let until = tokio::time::Instant::now() + time / 2;
    let deadline = until + time / 2;
    let declared = declared_in_files(collect_candidate_files(root, hint, true), name, until);
    let mut hits = Vec::new();
    for (path, index, col) in declared {
        if tokio::time::Instant::now() >= deadline || hits.len() >= MAX_UNINDEXED_DECLARATIONS {
            break;
        }
        let Ok(uri) = Url::from_file_path(&path) else {
            continue;
        };
        let hover_fut = execute_lsp_query(
            remote,
            root,
            &path,
            "textDocument/hover",
            serde_json::json!({
                "textDocument": { "uri": uri.to_string() },
                "position": { "line": index, "character": col }
            }),
        );
        let hover = match tokio::time::timeout_at(deadline, hover_fut).await {
            Ok(Ok(val)) => val,
            _ => serde_json::Value::Null,
        };
        if !hover.is_null() {
            hits.push(SymbolHit {
                path,
                name: name.to_string(),
                kind: "Declaration",
                container: None,
                line: index as u32 + 1,
                col: col as u32 + 1,
            });
        }
    }
    hits
}

/// Where the checkout's own source files declare `name` when the index has no symbol by that
/// name, and why the analyzer has nothing there: a file no target includes (it has no hover at
/// the declaration), or an item the index does not list (#379). Empty when no file declares it.
/// Functions and types come before variables and fields.
pub(crate) async fn unindexed_declarations(remote: SocketAddr, root: &Path, name: &str) -> String {
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return String::new();
    }
    let started = tokio::time::Instant::now();
    let deadline = started + UNINDEXED_DECLARATION_BUDGET;
    let mut out = String::new();
    let files = source_files(root)
        .filter(|path| crate::sync::engine_for_file(path).is_some())
        .take(MAX_SCANNED_FILES);
    // Half of the time is for the questions below.
    let until = started + UNINDEXED_DECLARATION_BUDGET / 2;
    let declared = declared_in_files(files, name, until);
    for (path, index, col) in declared.into_iter().take(MAX_UNINDEXED_DECLARATIONS) {
        let Ok(uri) = Url::from_file_path(&path) else {
            continue;
        };
        let hover_fut = execute_lsp_query(
            remote,
            root,
            &path,
            "textDocument/hover",
            serde_json::json!({
                "textDocument": { "uri": uri.to_string() },
                "position": { "line": index, "character": col }
            }),
        );
        let hover = match tokio::time::timeout_at(deadline, hover_fut).await {
            Ok(Ok(val)) => val,
            Ok(Err(_)) => serde_json::Value::Null,
            Err(_) => {
                tracing::warn!("unindexed declaration hover query timed out against budget");
                return out;
            }
        };

        let why = if hover.is_null() {
            if is_cargo_target_root(&path) {
                "in a Cargo target root that the analyzer has not loaded into its crate graph yet"
            } else {
                "in a file the analyzer does not load: no target includes it (for Rust, no \
                 `mod` chain from a crate root reaches it)"
            }
        } else if path.extension().is_some_and(|e| e == "swift") {
            // sourcekit-lsp answers `workspace/symbol` from a build index only; an extension's
            // members are not in a function body (#2014).
            "which the analyzer sees but lists no workspace symbols for until the package has a \
             build index: ask by its position or pass its file as `path`"
        } else {
            "which the analyzer sees but its index does not list (an item inside a function body \
             is not indexed): ask by its position"
        };
        let text = read_name_scan_text(&path).unwrap_or_default();
        out.push_str(&format!(
            "\n`{name}` is declared at {}:{}:{} (`{}`), {why}.",
            path.strip_prefix(root).unwrap_or(&path).display(),
            index + 1,
            col + 1,
            text.lines().nth(index).unwrap_or("").trim()
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use prod_code_testkit::{ScriptedGateway, Workspace};
    use serde_json::json;

    #[tokio::test]
    async fn a_name_means_the_function_and_variables_only_without_one() {
        let ws = Workspace::new(&[
            ("web/a.ts", &"let change = 1;\nlet other = 2;\n".repeat(12)),
            ("web/z.ts", "export function change() {}\n"),
        ]);
        let files = async |name: &str| {
            let hits = find_unindexed_declarations(&ws.root(), name, None).await;
            let file = |hit: SymbolHit| hit.path.file_name().unwrap().to_str().unwrap().to_string();
            hits.into_iter().map(file).collect::<Vec<_>>()
        };
        assert_eq!(files("change").await, ["z.ts"]);
        assert_eq!(files("other").await, ["a.ts"; 10]);
    }

    /// `fn change` stood behind the variables of its name, and three of them were the answer.
    #[tokio::test]
    async fn a_function_the_index_lacks_comes_before_variables_of_its_name() {
        let locals =
            "fn a() {\n    let change = 1;\n}\nfn b(change: u8) {\n    let change = 2;\n}\n";
        let ws = Workspace::new(&[
            (
                "Cargo.toml",
                "[package]\nname = \"shop\"\nversion = \"0.1.0\"\n",
            ),
            ("src/a.rs", &locals.repeat(4)),
            ("src/lib.rs", "mod a;\nmod z;\n"),
            (
                "src/z.rs",
                "pub fn change() {}\nstruct S;\nimpl S {\n    fn change(&self) {}\n}\n",
            ),
        ]);
        let gateway = ScriptedGateway::start(|_, _| json!({ "contents": "known" })).await;
        let enough = std::time::Duration::from_secs(120);
        let hits = find_loaded_within(enough, gateway.addr(), &ws.root(), "change", None).await;
        let places: Vec<_> = hits
            .iter()
            .map(|hit| {
                (
                    hit.path.file_name().unwrap().to_str().unwrap(),
                    hit.line,
                    hit.col,
                )
            })
            .collect();
        assert_eq!(places, [("z.rs", 1, 8), ("z.rs", 4, 8), ("a.rs", 2, 9)]);
    }
}
