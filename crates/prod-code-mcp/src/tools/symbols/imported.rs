/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A name the checkout imports from a dependency, found where it is imported.

use super::sources::{find_identifier_on_line, use_declaration_lines};
use super::types::SymbolHit;
use std::path::Path;

/// How many Rust files the search reads before it gives up.
const MAX_SCANNED_FILES: usize = 2_000;

/// The place where the checkout imports `name` (`use dep::module::Name;`), for a name no
/// declaration of the checkout has: an item of a dependency, which the workspace index does not
/// list. The analyzer answers a definition, hover or references there with the dependency's
/// item, as the position form does (#2112). The hint file is read first; one place is enough.
pub(crate) fn imported_name_hits(root: &Path, name: &str, hint: Option<&Path>) -> Vec<SymbolHit> {
    let hinted = hint
        .map(|h| {
            if h.is_absolute() {
                h.to_path_buf()
            } else {
                root.join(h)
            }
        })
        .filter(|p| p.is_file());
    let files = hinted
        .into_iter()
        .chain(super::nested_projects::source_files(root))
        .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
        .take(MAX_SCANNED_FILES);
    for path in files {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if find_identifier_on_line(&text, name).is_none() {
            continue;
        }
        let rows: Vec<&str> = text.lines().collect();
        for line in use_declaration_lines(&text) {
            let Some(row) = rows.get(line) else { continue };
            if let Some(at) = find_identifier_on_line(row, name) {
                return vec![SymbolHit {
                    path,
                    name: name.to_string(),
                    kind: "Import",
                    container: None,
                    line: line as u32 + 1,
                    col: row[..at].encode_utf16().count() as u32 + 1,
                }];
            }
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::imported_name_hits;

    #[test]
    fn the_first_import_of_the_name_is_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("src/a.rs"),
            "// LedgerEntry in a comment\nfn entry() -> LedgerEntryList {}\n",
        )
        .unwrap();
        std::fs::write(
            root.join("src/b.rs"),
            "use std::fmt;\nuse dep::{\n    book::{Level, LedgerEntry},\n    other,\n};\n\nfn f(_: LedgerEntry) {}\n",
        )
        .unwrap();
        let hits = imported_name_hits(root, "LedgerEntry", None);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert!(hits[0].path.ends_with("src/b.rs"), "{hits:?}");
        assert_eq!((hits[0].line, hits[0].col), (3, 19), "{hits:?}");
        // A name used but never imported, and a longer name, have no place.
        assert!(imported_name_hits(root, "Ledger", None).is_empty());
        assert!(imported_name_hits(root, "entry", None).is_empty());
    }
}
