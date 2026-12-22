/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Index positions that the current source has moved. After a merge or a branch switch the index
//! keeps the old lines until it is rebuilt, and a lookup by name answered with them (#2343).

use super::matching::{bare_symbol_name, owner_segments};
use super::search::local_declarations_in_file;
use super::sources::identifier_starts_at;
use super::types::SymbolHit;
use std::path::Path;

/// Moves each hit of a file of the checkout to where the source declares the name now. A hit
/// stays when its line still declares the name or its position is on the name, and when the
/// source has no declaration, or several that its owner does not tell apart.
pub(crate) fn at_current_positions(root: &Path, hits: Vec<SymbolHit>) -> Vec<SymbolHit> {
    let mut moved: Vec<SymbolHit> = Vec::with_capacity(hits.len());
    for mut hit in hits {
        if let Some((line, col)) = moved_to(root, &hit) {
            (hit.line, hit.col) = (line, col);
        }
        if !moved
            .iter()
            .any(|m| m.path == hit.path && m.line == hit.line && m.col == hit.col)
        {
            moved.push(hit);
        }
    }
    moved
}

fn moved_to(root: &Path, hit: &SymbolHit) -> Option<(u32, u32)> {
    if !hit.path.starts_with(root) {
        return None;
    }
    let name = bare_symbol_name(&hit.name);
    let text = std::fs::read_to_string(&hit.path).ok()?;
    let on_name = text
        .lines()
        .nth(hit.line.saturating_sub(1) as usize)
        .is_some_and(|row| identifier_starts_at(row, hit.col, name));
    if on_name {
        return None;
    }
    let mut declared = local_declarations_in_file(&hit.path, name);
    declared.retain(|d| d.kind != "Variable");
    if declared.iter().any(|d| d.line == hit.line) {
        return None;
    }
    if declared.len() > 1 {
        let owner = last_owner(hit)?;
        declared.retain(|d| last_owner(d).is_some_and(|o| o == owner));
    }
    match declared.as_slice() {
        [only] => Some((only.line, only.col)),
        _ => None,
    }
}

fn last_owner(hit: &SymbolHit) -> Option<String> {
    owner_segments(hit.container.as_deref()?).pop()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(path: &Path, name: &str, container: Option<&str>, line: u32, col: u32) -> SymbolHit {
        SymbolHit {
            path: path.to_path_buf(),
            name: name.to_string(),
            kind: "Function",
            container: container.map(str::to_string),
            line,
            col,
        }
    }

    #[test]
    fn a_hit_moves_only_to_one_declaration_of_its_owner() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lib.rs");
        std::fs::write(
            &file,
            "// one\n// two\npub struct A;\npub struct B;\nimpl A {\n    pub fn open() {}\n}\nimpl B {\n    pub fn open() {}\n}\npub fn alone() {}\n",
        )
        .unwrap();
        let at = |name: &str, container: Option<&str>, line, col| {
            let hits =
                at_current_positions(dir.path(), vec![hit(&file, name, container, line, col)]);
            (hits[0].line, hits[0].col)
        };
        assert_eq!(at("alone", None, 9, 8), (11, 8), "moved by two lines");
        assert_eq!(
            at("alone", None, 11, 1),
            (11, 1),
            "the line still declares it"
        );
        assert_eq!(
            at("open", Some("demo::B"), 7, 12),
            (9, 12),
            "the owner decides"
        );
        assert_eq!(
            at("open", None, 7, 12),
            (7, 12),
            "two declarations, no owner"
        );
        assert_eq!(at("gone", None, 7, 12), (7, 12), "no declaration");
    }
}
