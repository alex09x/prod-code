/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

mod refresh;
use super::background::{PASSAGE_THREADS, Vector, Vectors, rest_after};
use super::collect::{canonical_root, normalize_relative_path, unindexed_language_of};
use super::graph::WorkspaceIndex;
use super::parser::language_of;
use super::scoring::rank_with;
use super::types::{EMBED_BATCH, Found};
use crate::embed::Embed;
use prod_code_protocol::DenseStatus;
use refresh::{file_name, note_skipped, skipped_summary};
pub(crate) use refresh::{refresh, reindex_one};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// The embedding model: not looked for yet, loaded, or known to be missing.
pub(crate) enum Model {
    Unloaded(PathBuf),
    Ready(Box<dyn Embed>),
    Missing,
}

/// Processor threads of the model that embeds a question, which somebody waits for.
const QUERY_THREADS: usize = 8;

/// Every workspace's index, built lazily and kept until the gateway stops. Cloning shares it.
#[derive(Clone)]
pub struct SearchIndexes {
    pub(crate) files: Arc<super::files::Cache>,
    pub(crate) inner: Arc<Inner>,
}

/// The model is held twice, once for questions and once for the background pass, because a
/// search must never wait for that pass: a batch of `EMBED_BATCH` declarations keeps its model
/// busy for hundreds of milliseconds, seconds on a loaded node, and one shared model made every
/// question wait for the batch in progress. Handing one model over between smaller batches
/// would still make a question wait for the batch that holds it. The price of a second session
/// is one more copy of the model in memory (tens of megabytes for BGE-small), loaded from the
/// same directory.
pub(crate) struct Inner {
    pub(crate) by_workspace: Mutex<HashMap<PathBuf, WorkspaceIndex>>,
    /// Embeds questions; only a search takes it.
    pub(crate) query_model: Mutex<Model>,
    /// Embeds declarations; only the background pass (and `embed_pending`) takes it.
    pub(crate) passage_model: Mutex<Model>,
    /// Workspaces a background pass is embedding right now.
    pub(crate) embedding: Mutex<HashSet<PathBuf>>,
    /// The model for declarations is missing or failed to load, which it then stays. A flag of
    /// its own, so a search learns it without waiting for the model a batch may hold (#1485).
    pub(crate) passages_missing: std::sync::atomic::AtomicBool,
    /// The vectors of all workspaces, by the text they were computed from.
    pub(crate) vectors: Mutex<Vectors>,
    /// Held by a background pass while it works on a batch and rests after it. The passes take
    /// turns: together they leave the node to its commands, and none computes what another one
    /// is computing.
    turn: Mutex<()>,
    /// Unique file-entry identities, including across workspace eviction and recreation.
    pub(crate) next_generation: AtomicU64,
}

impl Default for SearchIndexes {
    fn default() -> Self {
        Self::with(Model::Missing, Model::Missing)
    }
}

impl SearchIndexes {
    /// Lexical search only.
    pub fn new() -> Self {
        Self::default()
    }

    /// Lexical and dense search, with the model in `dir` loaded on the first query. A missing or
    /// broken model leaves the search lexical.
    pub fn with_model_dir(dir: PathBuf) -> Self {
        Self::with(Model::Unloaded(dir.clone()), Model::Unloaded(dir))
    }

    /// Lexical and dense search with these embedders: one for questions, one for declarations.
    /// They must be the same model, or the two kinds of vector do not compare.
    pub fn with_embedders(query: Box<dyn Embed>, passages: Box<dyn Embed>) -> Self {
        Self::with(Model::Ready(query), Model::Ready(passages))
    }

    fn with(query: Model, passages: Model) -> Self {
        let passages_missing = matches!(passages, Model::Missing);
        Self {
            files: Arc::default(),
            inner: Arc::new(Inner {
                by_workspace: Mutex::new(HashMap::new()),
                query_model: Mutex::new(query),
                passage_model: Mutex::new(passages),
                embedding: Mutex::new(HashSet::new()),
                passages_missing: std::sync::atomic::AtomicBool::new(passages_missing),
                vectors: Mutex::default(),
                turn: Mutex::default(),
                next_generation: AtomicU64::new(0),
            }),
        }
    }

    /// A gateway whose model for questions works and whose model for declarations does not:
    /// what a failed second load leaves (#1485).
    #[cfg(test)]
    pub(crate) fn with_query_model_only(query: Box<dyn Embed>) -> Self {
        Self::with(Model::Ready(query), Model::Missing)
    }

    /// Refreshes the workspace's index against the files on disk and runs the query, both
    /// ways when there is a model. Declarations without a vector are embedded in the
    /// background afterwards.
    pub fn search(&self, root: &Path, query: &str, limit: usize, subpath: Option<&str>) -> Found {
        let root = canonical_root(root);
        let query_vector = self.inner.query_vector(query);
        let found = {
            let mut guard = self.inner.lock_indexes();
            let index = guard.entry(root.clone()).or_default();
            if !index.built {
                refresh(&root, index, &self.inner.next_generation);
                index.built = true;
                self.inner.take_known_vectors(index);
            } else if !index.pending.is_empty() {
                let pending = std::mem::take(&mut index.pending);
                // The entries of before keep their vectors known until the new ones have them.
                let mut replaced = Vec::new();
                for rel in pending {
                    if language_of(file_name(&rel)).is_some() {
                        let generations = &self.inner.next_generation;
                        replaced.push(reindex_one(&root, index, &rel, generations));
                    } else {
                        note_skipped(&root, index, &rel);
                    }
                }
                index.rebuild_graph();
                self.inner.take_known_vectors(index);
            }
            let embedded = index.declarations().filter(|d| d.vector.is_some()).count();
            let with_vectors = query_vector.as_deref().filter(|_| embedded > 0);
            // A model for declarations that failed to load stays failed: say so, and start no
            // background pass that would embed nothing (#1485).
            let embedding = !self.inner.passages_failed();
            Found {
                hits: rank_with(index, query, with_vectors, limit, subpath),
                files: index.files.len(),
                skipped_languages: skipped_summary(&index.skipped),
                declarations: index.len(),
                dense: query_vector.as_ref().map(|_| DenseStatus {
                    used: embedded > 0,
                    embedded,
                    embedding,
                }),
                graph_fused: true,
            }
        };
        if found
            .dense
            .as_ref()
            .is_some_and(|d| d.embedding && d.embedded < found.declarations)
        {
            self.embed_in_background(&root);
        }
        found
    }

    /// Starts a background pass that embeds every declaration of the workspace still without a
    /// vector, unless one is already running for it.
    fn embed_in_background(&self, root: &Path) {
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
            let started = Instant::now();
            let mut done = 0usize;
            loop {
                let turn = inner.turn.lock().unwrap_or_else(|e| e.into_inner());
                let batch = Instant::now();
                let n = inner.embed_pending(&root, EMBED_BATCH);
                if n == 0 {
                    break;
                }
                done += n;
                let busy = crate::state::process::command_running();
                std::thread::sleep(rest_after(batch.elapsed(), busy));
                drop(turn);
                // The lock goes to whoever asks first, so give another pass the time to ask.
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            tracing::info!(
                "embedded {done} declaration(s) of {} in {:.1}s",
                root.display(),
                started.elapsed().as_secs_f64()
            );
            inner
                .embedding
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&root);
        });
    }

    /// Embeds up to `max` declarations of the workspace that have no vector yet, in the calling
    /// thread. Returns how many got one.
    pub fn embed_pending(&self, root: &Path, max: usize) -> usize {
        self.inner.embed_pending(&canonical_root(root), max)
    }

    /// Records that these workspace-relative paths were written or deleted, so the next query
    /// reindexes exactly them instead of walking the tree.
    pub fn invalidate<I, S>(&self, root: &Path, paths: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let root = canonical_root(root);
        let paths: Vec<_> = paths.into_iter().collect();
        self.files.invalidate(&root, &paths);
        let mut guard = self.inner.lock_indexes();
        let Some(index) = guard.get_mut(&root) else {
            return;
        };
        for path in paths {
            let Some(rel) = normalize_relative_path(path.as_ref()) else {
                continue;
            };
            let name = file_name(&rel);
            if language_of(name).is_some() || unindexed_language_of(name).is_some() {
                index.pending.push(rel);
            }
        }
    }

    /// Drops a workspace's index (its engine was evicted or its directory pruned).
    pub fn forget(&self, root: &Path) {
        let root = canonical_root(root);
        self.files.forget(&root);
        self.inner.lock_indexes().remove(&root);
    }
}

impl Inner {
    /// Whether the model for declarations is known to be missing (#1485).
    pub(crate) fn passages_failed(&self) -> bool {
        self.passages_missing.load(Ordering::Acquire)
    }

    pub(crate) fn lock_indexes(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<PathBuf, WorkspaceIndex>> {
        self.by_workspace.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn query_vector(&self, query: &str) -> Option<Vec<f32>> {
        match &mut *loaded(&self.query_model, "questions", QUERY_THREADS) {
            Model::Ready(model) => model
                .query(query)
                .map_err(|err| tracing::warn!("embedding the query failed: {err:#}"))
                .ok(),
            _ => None,
        }
    }

    /// Gives the declarations without a vector those that are known for their text, from
    /// another workspace or from before an edit.
    fn take_known_vectors(&self, index: &mut WorkspaceIndex) {
        let vectors = self.vectors.lock().unwrap_or_else(|e| e.into_inner());
        for entry in index.files.values_mut() {
            for decl in entry.decls.iter_mut().filter(|d| d.vector.is_none()) {
                decl.vector = vectors.get(&decl.passage());
            }
        }
    }

    pub(crate) fn embed_pending(&self, root: &Path, max: usize) -> usize {
        let mut installed = 0;
        // What to embed, taken under the index lock and computed without it, so queries go on.
        let mut batch: Vec<(String, u64, usize, String)> = Vec::new();
        {
            let mut guard = self.lock_indexes();
            let Some(index) = guard.get_mut(root) else {
                return 0;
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
                // The pass of another workspace may have computed it since this one began.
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
            return installed;
        }
        let texts: Vec<String> = batch.iter().map(|(_, _, _, text)| text.clone()).collect();
        let vectors = match &mut *loaded(&self.passage_model, "declarations", PASSAGE_THREADS) {
            Model::Ready(model) => match model.passages(&texts) {
                Ok(vectors) => vectors,
                Err(err) => {
                    tracing::warn!("embedding declarations failed: {err:#}");
                    return installed;
                }
            },
            Model::Missing => {
                self.passages_missing.store(true, Ordering::Release);
                return installed;
            }
            Model::Unloaded(_) => return installed,
        };
        let mut guard = self.lock_indexes();
        let Some(index) = guard.get_mut(root) else {
            return installed;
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
        installed
    }
}

/// The model in `slot`, loaded on first use; `purpose` names it in the log. `Missing` when there
/// is none or it failed; the failure is logged once per slot and the search stays lexical.
fn loaded<'a>(
    slot: &'a Mutex<Model>,
    purpose: &str,
    threads: usize,
) -> std::sync::MutexGuard<'a, Model> {
    let mut model = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Model::Unloaded(dir) = &*model {
        *model = match crate::embed::OnnxEmbedder::load(dir, threads) {
            Ok(loaded) => {
                tracing::info!(
                    "embedding model for {purpose} loaded from {}",
                    dir.display()
                );
                Model::Ready(Box::new(loaded))
            }
            Err(err) => {
                tracing::warn!("no dense search: {err:#}");
                Model::Missing
            }
        };
    }
    model
}
