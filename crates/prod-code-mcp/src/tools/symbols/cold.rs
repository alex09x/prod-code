/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A bare name asked while the server still loads its project is answered from its one
//! top-level declaration in the sources (#2115).

use super::across_projects::read_name_scan_text;
use super::declared_at::{Ranked, scan_declarations};
use super::types::SymbolHit;
use std::path::Path;

/// How long a bare name waits for `workspace/symbol` before the sources' declarations are read.
pub(super) const COLD_SEARCH_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);

/// The most declarations read; a scan that reaches it proves no name unique.
const SCAN_CAP: usize = 50;

/// Words that may stand before a declared name at the top of a file.
const DECLARING: &[&str] = &[
    "export",
    "default",
    "declare",
    "abstract",
    "async",
    "pub",
    "unsafe",
    "fn",
    "struct",
    "enum",
    "trait",
    "type",
    "union",
    "mod",
    "const",
    "static",
    "func",
    "function",
    "function*",
    "class",
    "interface",
    "def",
    "let",
    "var",
    "val",
    "protocol",
    "actor",
    "typealias",
    "public",
    "final",
    "open",
    "internal",
];

/// [`sole_top_level_declaration`] off the async executor, for a search still waiting on its server.
pub(super) async fn sole_declaration_while_loading(root: &Path, name: &str) -> Option<SymbolHit> {
    let (scan_root, scan_name) = (root.to_path_buf(), name.to_string());
    tokio::task::spawn_blocking(move || sole_top_level_declaration(&scan_root, &scan_name))
        .await
        .ok()
        .flatten()
}

/// Whether the declarations found so far show that no more of them will name just one.
fn proves_nothing([of_the_name, items, rest]: &Ranked) -> bool {
    of_the_name.len() > 1 || of_the_name.len() + items.len() + rest.len() >= SCAN_CAP
}

/// The one declaration of exactly `name` in the checkout's sources, when it is the only one and
/// stands at the top of its file. In Rust a bare name means an item, whatever variables and fields
/// have it too, and the index lists none of these. A member, a field, a nested binding or a second
/// candidate is left to the server, whose kinds, owners and ranking the sources do not give.
pub(super) fn sole_top_level_declaration(root: &Path, name: &str) -> Option<SymbolHit> {
    let found = scan_declarations(root, name, None, SCAN_CAP, proves_nothing)?;
    if proves_nothing(&found) {
        return None;
    }
    let [mut meant, _, mut rest] = found;
    let is_rust = |hit: &SymbolHit| hit.path.extension().is_some_and(|is| is == "rs");
    rest.retain(|hit| hit.name == name && (meant.is_empty() || !is_rust(hit)));
    meant.extend(rest);
    let only = meant.pop().filter(|_| meant.is_empty())?;
    let text = read_name_scan_text(&only.path)?;
    let line = text.lines().nth((only.line as usize).checked_sub(1)?)?;
    is_top_level_declaration(line, (only.col as usize).checked_sub(1)?).then_some(only)
}

/// Whether the name at 0-based character column `col` of `line` is declared at the top of its
/// file: the line is not indented and only declaring words stand before the name
/// (`export async function`, `pub(crate) fn`, `func`, `class`).
fn is_top_level_declaration(line: &str, col: usize) -> bool {
    if line.starts_with(char::is_whitespace) {
        return false;
    }
    let before: String = line.chars().take(col).collect();
    before
        .split_whitespace()
        .all(|word| DECLARING.contains(&word) || word.starts_with("pub("))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_declaration_at_the_top_of_its_file_answers_without_the_server() {
        for (line, name) in [
            ("export function updateLanes(lanes) {", "updateLanes"),
            ("export const MODEL_ASK = 3;", "MODEL_ASK"),
            ("function drawBoard() {}", "drawBoard"),
            ("pub(crate) async fn record(x: i32) {}", "record"),
            ("pub struct Ledger {", "Ledger"),
            ("func Run(ctx context.Context) error {", "Run"),
            ("async def fetch(url):", "fetch"),
        ] {
            let col = line.find(name).unwrap();
            assert!(is_top_level_declaration(line, col), "{line}");
        }
        for (line, name) in [
            ("    pub fn run(&self) {}", "run"),
            ("    pub WireMessage: u8,", "WireMessage"),
            ("impl Alpha { pub fn run(&self) {} }", "run"),
            ("pub struct S { pub WireMessage: u8 }", "WireMessage"),
            ("func (s *Server) Run() error {", "Run"),
            ("\tdef helper(self):", "helper"),
        ] {
            let col = line.find(name).unwrap();
            assert!(!is_top_level_declaration(line, col), "{line}");
        }
    }

    #[test]
    fn enum_pattern_paths_do_not_hide_the_only_declaration() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lib.rs");
        std::fs::write(
            &file,
            "pub enum DefKind { Impl, Other }\n\
             fn inspect(value: DefKind) {\n    let DefKind::Impl = value else { return };\n}\n",
        )
        .unwrap();
        let hit = sole_top_level_declaration(dir.path(), "DefKind").unwrap();
        assert_eq!((hit.path, hit.line, hit.col), (file, 1, 10));
    }

    /// The answer of the server waits for the scan, so a common name must not have every file read.
    #[test]
    fn a_scan_ends_where_no_name_can_be_the_only_one() {
        for first in [
            "pub fn name() {}\npub fn name() {}\n",
            &"    let name = 1;\n".repeat(SCAN_CAP),
        ] {
            let dir = tempfile::Builder::new().prefix("cold").tempdir().unwrap();
            std::fs::write(dir.path().join("a.rs"), first).unwrap();
            std::fs::write(dir.path().join("b.rs"), "pub fn name() {}\n").unwrap();
            let hits = scan_declarations(dir.path(), "name", None, SCAN_CAP, proves_nothing);
            let hits = hits.expect("in time").concat();
            assert!(
                hits.iter().all(|hit| hit.path.ends_with("a.rs")),
                "{hits:?}"
            );
            assert!(sole_top_level_declaration(dir.path(), "name").is_none());
        }
    }

    #[test]
    fn a_name_declared_twice_or_only_as_a_member_is_left_to_the_server() {
        let dir = tempfile::Builder::new().prefix("cold").tempdir().unwrap();
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"demo\"\n",
        )
        .unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.rs"), "pub fn record(x: i32) {}\n").unwrap();
        std::fs::write(src.join("b.rs"), "pub fn record(y: &str) {}\n").unwrap();
        std::fs::write(
            src.join("c.rs"),
            "pub struct Alpha;\nimpl Alpha {\n    pub fn run(&self) {}\n    fn all() { let lonely = 1; }\n}\npub fn lonely() {}\n",
        )
        .unwrap();

        assert!(sole_top_level_declaration(dir.path(), "record").is_none());
        assert!(sole_top_level_declaration(dir.path(), "run").is_none());
        let hit = sole_top_level_declaration(dir.path(), "lonely").expect("one top-level fn");
        assert_eq!((hit.line, hit.col), (6, 8));
        assert!(hit.path.ends_with("src/c.rs"), "{}", hit.path.display());

        // Other servers list the properties of the name too, and a rename must not choose.
        let text =
            "export function format() {}\nexport interface Options {\n  format: string;\n}\n";
        std::fs::write(src.join("d.ts"), text).unwrap();
        assert!(sole_top_level_declaration(dir.path(), "format").is_none());
    }
}
