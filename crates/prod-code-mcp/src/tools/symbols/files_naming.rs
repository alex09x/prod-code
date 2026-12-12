/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::across_projects::MAX_OUTLINED_FILES;
use super::nested_projects::{names_word, read_name_scan_text, source_files};
use super::unindexed::declared_at;
use std::path::Path;

/// Files of `engine`'s language under `dir` whose text has `name` as a word, prioritizing files
/// that declare `name` (and optionally also mention `qualifier`).
pub(crate) fn files_naming_qualified(
    dir: &Path,
    engine: &str,
    name: &str,
    qualifier: Option<&str>,
    deadline: tokio::time::Instant,
) -> Vec<std::path::PathBuf> {
    let mut files: Vec<(bool, bool, std::path::PathBuf)> = Vec::new();
    for path in source_files(dir).filter(|path| crate::sync::engine_for_file(path) == Some(engine))
    {
        if tokio::time::Instant::now() >= deadline {
            break;
        }
        let Some(text) = read_name_scan_text(&path) else {
            continue;
        };
        if !names_word(&text, name) {
            continue;
        }
        let has_qual = qualifier.is_none_or(|q| names_word(&text, q));
        let has_decl = text.lines().any(|line| declared_at(line, name).is_some());
        files.push((has_qual, has_decl, path));
        if files.iter().filter(|(q, d, _)| *q && *d).count() >= MAX_OUTLINED_FILES {
            break;
        }
        if files.len() >= MAX_OUTLINED_FILES * 4 {
            break;
        }
    }
    files.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    let any_qual = files.iter().any(|(q, _, _)| *q);
    let any_decl = files
        .iter()
        .filter(|(q, _, _)| !any_qual || *q)
        .any(|(_, d, _)| *d);
    files
        .into_iter()
        .filter(|(q, d, _)| (!any_qual || *q) && (!any_decl || *d))
        .map(|(_, _, p)| p)
        .take(MAX_OUTLINED_FILES)
        .collect()
}
