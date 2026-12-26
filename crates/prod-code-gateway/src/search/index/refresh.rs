/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use crate::search::{
    FileEntry, Indexed, MAX_FILE_BYTES, WorkspaceIndex,
    collect::{collect_source_files, source_path, unindexed_language_of},
    declarations_in,
};
use prod_code_protocol::SkippedLanguage;
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

/// Walks the workspace copy and reindexes files whose stamp changed.
pub(crate) fn refresh(root: &Path, index: &mut WorkspaceIndex, generations: &AtomicU64) {
    let mut present = Vec::new();
    let mut skipped = Vec::new();
    collect_source_files(root, root, &mut present, &mut skipped);
    index.skipped = skipped.into_iter().collect();
    let mut seen: HashMap<String, ()> = HashMap::with_capacity(present.len());
    for (rel, path) in present {
        seen.insert(rel.clone(), ());
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.len() > MAX_FILE_BYTES {
            continue;
        }
        let stamp = (
            meta.len(),
            meta.modified()
                .ok()
                .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0),
        );
        if index.files.get(&rel).map(|f| f.stamp) == Some(stamp) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let decls = declarations_in(&rel, &text)
            .into_iter()
            .map(Indexed::new)
            .collect();
        index.files.insert(
            rel,
            FileEntry {
                stamp,
                generation: generations.fetch_add(1, Ordering::Relaxed),
                decls,
            },
        );
    }
    index.files.retain(|rel, _| seen.contains_key(rel));
    index.rebuild_graph();
}

pub(super) fn file_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

/// Records or forgets an unindexed-language file after the sync layer touched it.
pub(super) fn note_skipped(root: &Path, index: &mut WorkspaceIndex, rel: &str) {
    let Some(language) = unindexed_language_of(file_name(rel)) else {
        return;
    };
    match source_path(root, rel) {
        Some(path) if path.is_file() => {
            index.skipped.insert(rel.to_string(), language);
        }
        _ => {
            index.skipped.remove(rel);
        }
    }
}

/// Files per skipped language, by language name.
pub(super) fn skipped_summary(skipped: &BTreeMap<String, &'static str>) -> Vec<SkippedLanguage> {
    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    for language in skipped.values() {
        *counts.entry(language).or_default() += 1;
    }
    counts
        .into_iter()
        .map(|(language, files)| SkippedLanguage {
            language: language.to_string(),
            files,
        })
        .collect()
}

/// Reindexes one file after the sync layer wrote or removed it. Returns the entry it had.
pub(crate) fn reindex_one(
    root: &Path,
    index: &mut WorkspaceIndex,
    rel: &str,
    generations: &AtomicU64,
) -> Option<FileEntry> {
    let Some(path) = source_path(root, rel) else {
        return index.files.remove(rel);
    };
    let Ok(meta) = std::fs::metadata(&path) else {
        return index.files.remove(rel);
    };
    if meta.len() > MAX_FILE_BYTES {
        return index.files.remove(rel);
    }
    let stamp = (
        meta.len(),
        meta.modified()
            .ok()
            .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0),
    );
    let Ok(text) = std::fs::read_to_string(&path) else {
        return index.files.remove(rel);
    };
    let decls = declarations_in(rel, &text)
        .into_iter()
        .map(Indexed::new)
        .collect();
    index.files.insert(
        rel.to_string(),
        FileEntry {
            stamp,
            generation: generations.fetch_add(1, Ordering::Relaxed),
            decls,
        },
    )
}
