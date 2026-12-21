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
    Snapshot,
    syntax::{Analyzer, Parsed},
};
use crate::search::{
    MAX_FILE_BYTES,
    collect::{normalize_relative_path, source_path},
    scoring::path_is_in_scope,
};
use anyhow::{Result, ensure};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const MAX_FILES: usize = 25_000;
const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_WORKSPACES: usize = 2;

fn visible(name: &str) -> bool {
    !matches!(
        name,
        "target" | "node_modules" | "__pycache__" | "venv" | "dist" | "vendor"
    ) && (!name.starts_with('.') || name == ".config")
        && !name.contains(['\n', '\r', '\\'])
}

fn walk(root: &Path, scope: Option<&str>) -> Result<Vec<String>> {
    let mut paths = vec![];
    let mut dirs = vec![String::new()];
    while let Some(parent) = dirs.pop() {
        let dir = if parent.is_empty() {
            root.to_path_buf()
        } else {
            let Some(path) = source_path(root, &parent) else {
                continue;
            };
            path
        };
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !visible(&name) {
                continue;
            }
            let p = if parent.is_empty() {
                name
            } else {
                format!("{parent}/{name}")
            };
            let kind = entry.file_type()?;
            if kind.is_dir()
                && scope.is_none_or(|s| path_is_in_scope(&p, s) || path_is_in_scope(s, &p))
            {
                dirs.push(p);
            } else if kind.is_file() && scope.is_none_or(|s| path_is_in_scope(&p, s)) {
                paths.push(p);
            }
            ensure!(
                paths.len() + dirs.len() <= MAX_FILES,
                "file search exceeds {MAX_FILES} entries; narrow the search path"
            );
        }
    }
    paths.sort();
    Ok(paths)
}

fn text(root: &Path, rel: &str) -> Option<String> {
    let p = source_path(root, rel)?;
    let metadata = p.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return None;
    }
    let mut data = String::new();
    fs::File::open(&p)
        .ok()?
        .take(MAX_FILE_BYTES + 1)
        .read_to_string(&mut data)
        .ok()?;
    (data.len() as u64 <= MAX_FILE_BYTES && !data.contains('\0')).then_some(data)
}

#[derive(Default)]
struct State {
    scope: Option<String>,
    snapshot: Option<Snapshot>,
    parsed: HashMap<String, Parsed>,
}
#[derive(Default)]
pub(super) struct Entry {
    pending: Mutex<HashSet<String>>,
    state: Mutex<State>,
}
impl Entry {
    pub(super) fn read<R>(
        &self,
        root: &Path,
        scope: Option<&str>,
        f: impl FnOnce(&Snapshot) -> Result<R>,
    ) -> Result<R> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut dirty =
            std::mem::take(&mut *self.pending.lock().unwrap_or_else(|e| e.into_inner()));
        dirty.retain(|p| scope.is_none_or(|s| path_is_in_scope(p, s) || path_is_in_scope(s, p)));
        if state.scope.as_deref() != scope {
            *state = State {
                scope: scope.map(str::to_owned),
                ..State::default()
            };
        }
        if let Some(snapshot) = &state.snapshot {
            // A sync can report a touched path even when the bytes are identical.
            // Do not discard a warm index for a timestamp-only update.
            dirty.retain(|rel| {
                let Some(old) = snapshot.docs.get(rel) else {
                    return true;
                };
                text(root, rel).as_ref() != Some(old)
            });
            if dirty.is_empty() {
                return f(snapshot);
            }
        }
        // Take the previous snapshot out before rebuilding. A failed refresh must
        // never serve stale data, and the obsolete postings can be released first.
        let mut docs = if let Some(old) = state.snapshot.take() {
            old.docs
        } else {
            state.parsed.clear();
            HashMap::new()
        };
        let mut analyzer = Analyzer::new();
        let paths = walk(root, scope)?;
        let mut bytes = 0usize;
        let mut items = Vec::with_capacity(paths.len());
        let mut parsed = HashMap::new();
        for p in paths {
            let unchanged = !dirty.contains(&p);
            let previous = if unchanged { docs.remove(&p) } else { None };
            let keep = previous.is_some();
            let Some(content) = previous.or_else(|| text(root, &p)) else {
                continue;
            };
            bytes += content.len();
            ensure!(
                bytes <= MAX_BYTES,
                "file search exceeds 64 MiB of text; narrow the search path"
            );
            let info = if keep { state.parsed.remove(&p) } else { None }
                .unwrap_or_else(|| analyzer.analyze(&p, &content));
            parsed.insert(p.clone(), info);
            items.push((p, content));
        }
        let snapshot = Snapshot::build(items, &parsed)?;
        state.parsed = parsed;
        state.snapshot = Some(snapshot);
        f(state.snapshot.as_ref().expect("snapshot just installed"))
    }
}

#[derive(Default)]
pub(crate) struct Cache(Mutex<VecDeque<(PathBuf, Arc<Entry>)>>);
impl Cache {
    pub(super) fn entry(&self, root: &Path) -> Arc<Entry> {
        let mut list = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let entry = list
            .iter()
            .position(|(p, _)| p == root)
            .and_then(|i| list.remove(i))
            .map(|(_, entry)| entry)
            .unwrap_or_default();
        list.push_front((root.to_path_buf(), Arc::clone(&entry)));
        list.truncate(MAX_WORKSPACES);
        entry
    }
    pub(crate) fn invalidate<S: AsRef<str>>(&self, root: &Path, paths: &[S]) {
        let list = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, entry)) = list.iter().find(|(p, _)| p == root) {
            let mut pending = entry.pending.lock().unwrap_or_else(|e| e.into_inner());
            pending.extend(
                paths
                    .iter()
                    .filter_map(|s| normalize_relative_path(s.as_ref())),
            );
        }
    }
    pub(crate) fn forget(&self, root: &Path) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(p, _)| p != root);
    }
}
