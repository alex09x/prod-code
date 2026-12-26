/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The dense vectors of declarations: taken from what is known, or computed by a background pass.

use super::{Inner, Model, SearchIndexes, loaded};
use crate::search::background::{PASSAGE_THREADS, Vector, rest_after};
use crate::search::graph::WorkspaceIndex;
use crate::search::types::EMBED_BATCH;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

impl SearchIndexes {
    /// Starts a background pass that embeds every declaration of the workspace still without a
    /// vector, unless one is already running for it.
    pub(super) fn embed_in_background(&self, root: &Path) {
        {
            let mut running = self
                .inner
                .embedding
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !running.insert(root.to_path_buf()) {
                return;
            }
        }
        let inner = Arc::clone(&self.inner);
        let root = root.to_path_buf();
        std::thread::spawn(move || {
            let running = || inner.embedding.lock().unwrap_or_else(|e| e.into_inner());
            let started = Instant::now();
            let mut done = 0usize;
            loop {
                let (n, worked) = inner.embed_pending(&root, EMBED_BATCH);
                if n == 0 {
                    break;
                }
                done += n;
                let passes = running().len();
                let busy = crate::state::process::command_running();
                std::thread::sleep(rest_after(worked, busy, passes));
            }
            tracing::info!(
                "embedded {done} declaration(s) of {} in {:.1}s",
                root.display(),
                started.elapsed().as_secs_f64()
            );
            running().remove(&root);
        });
    }
}

impl Inner {
    /// Gives the declarations without a vector those that are known for their text, from
    /// another workspace or from before an edit.
    pub(super) fn take_known_vectors(&self, index: &mut WorkspaceIndex) {
        let vectors = self.vectors.lock().unwrap_or_else(|e| e.into_inner());
        for entry in index.files.values_mut() {
            for decl in entry.decls.iter_mut().filter(|d| d.vector.is_none()) {
                decl.vector = vectors.get(&decl.passage());
            }
        }
    }

    /// Gives up to `max` declarations of the workspace a vector, and more when they are known.
    /// Returns how many got one, and how long the model worked.
    pub(crate) fn embed_pending(&self, root: &Path, max: usize) -> (usize, Duration) {
        let mut installed = 0;
        // Taken first and held to the end: a pass that chose its texts while another one computes
        // would compute the same ones.
        let mut model = loaded(&self.passage_model, "declarations", PASSAGE_THREADS);
        let model = match &mut *model {
            Model::Ready(model) => model,
            Model::Missing => {
                self.passages_missing.store(true, Ordering::Release);
                return (0, Duration::ZERO);
            }
            Model::Unloaded(_) => return (0, Duration::ZERO),
        };
        // What to embed, taken under the index lock and computed without it, so queries go on.
        let mut batch: Vec<(String, u64, usize, String)> = Vec::new();
        {
            let mut guard = self.lock_indexes();
            let Some(index) = guard.get_mut(root) else {
                return (0, Duration::ZERO);
            };
            let known = self.vectors.lock().unwrap_or_else(|e| e.into_inner());
            let without = index.files.iter_mut().flat_map(|(rel, entry)| {
                let generation = entry.generation;
                let decls = entry.decls.iter_mut().enumerate();
                decls
                    .filter(|(_, decl)| decl.vector.is_none())
                    .map(move |(i, decl)| (rel, generation, i, decl))
            });
            for (rel, generation, i, decl) in without {
                if batch.len() == max.saturating_mul(16) {
                    break;
                }
                let text = decl.passage();
                // The pass of another workspace has computed it since this one began.
                decl.vector = known.get(&text);
                if decl.vector.is_some() {
                    installed += 1;
                } else {
                    batch.push((rel.clone(), generation, i, text));
                }
            }
        }
        // A batch is as wide as its longest text, so texts of one length go together.
        batch.sort_by_key(|(_, _, _, text)| text.len());
        batch.truncate(max);
        if batch.is_empty() {
            return (installed, Duration::ZERO);
        }
        let texts: Vec<String> = batch.iter().map(|(_, _, _, text)| text.clone()).collect();
        let started = Instant::now();
        let vectors = match model.passages(&texts) {
            Ok(vectors) => vectors,
            Err(err) => {
                tracing::warn!("embedding declarations failed: {err:#}");
                return (installed, started.elapsed());
            }
        };
        let worked = started.elapsed();
        let mut guard = self.lock_indexes();
        let Some(index) = guard.get_mut(root) else {
            return (installed, worked);
        };
        let mut known = self.vectors.lock().unwrap_or_else(|e| e.into_inner());
        for ((rel, generation, i, text), vector) in batch.into_iter().zip(vectors) {
            let vector = known.get(&text).unwrap_or_else(|| Vector::new(vector));
            known.keep(&text, &vector);
            // A replacement entry has new declarations; they wait for the next batch.
            if let Some(entry) = index.files.get_mut(&rel)
                && entry.generation == generation
                && let Some(decl) = entry.decls.get_mut(i)
            {
                decl.vector = Some(vector);
                installed += 1;
            }
        }
        (installed, worked)
    }
}
