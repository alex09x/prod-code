/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What the background passes give the model to compute, and when they rest.

use super::super::index::SearchIndexes;
use super::super::types::EMBED_BATCH;
use super::fixtures::{Concepts, Counting, wait_for_background};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Indexes with a model that counts the texts it computes, 5 ms for each batch.
fn counted() -> (SearchIndexes, Arc<AtomicUsize>) {
    let computed = Arc::default();
    let passages = Counting(Arc::clone(&computed));
    let indexes = SearchIndexes::with_embedders(Box::new(Concepts), Box::new(passages));
    (indexes, computed)
}

/// A workspace with this many declarations, each in a file of its own.
fn workspace(storage: &Path, name: &str, steps: usize) -> PathBuf {
    let root = std::fs::canonicalize(storage).unwrap().join(name);
    std::fs::create_dir(&root).unwrap();
    for n in 0..steps {
        let source = format!("/// Step {n}.\npub fn step_{n}() {{}}\n");
        std::fs::write(root.join(format!("step_{n}.rs")), source).unwrap();
    }
    root
}

fn embedded(indexes: &SearchIndexes, root: &Path) -> usize {
    let found = indexes.search(root, "step", 5, None);
    found.dense.expect("there is a model").embedded
}

/// Three worktrees of one repository are searched at once, so their passes overlap.
#[test]
fn the_passes_of_several_worktrees_compute_a_text_once() {
    let dir = tempfile::tempdir().unwrap();
    let steps = 600;
    let worktrees = ["a", "b", "c"].map(|name| workspace(dir.path(), name, steps));
    let (indexes, computed) = counted();
    for root in &worktrees {
        embedded(&indexes, root);
    }
    for root in &worktrees {
        wait_for_background(&indexes, root);
        assert_eq!(embedded(&indexes, root), steps, "{}", root.display());
    }
    let computed = computed.load(Ordering::Relaxed);
    assert_eq!(computed, steps, "of {} declarations", 3 * steps);
}

#[test]
fn an_edit_keeps_the_vectors_of_the_declarations_it_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let root = workspace(dir.path(), "a", 0);
    let source = |steps: usize| {
        let step = |n: usize| format!("/// Step {n}.\npub fn step_{n}() {{}}\n");
        (0..steps).map(step).collect::<String>()
    };
    std::fs::write(root.join("steps.rs"), source(50)).unwrap();
    let (indexes, computed) = counted();
    embedded(&indexes, &root);
    wait_for_background(&indexes, &root);
    assert_eq!(computed.load(Ordering::Relaxed), 50);

    std::fs::write(root.join("steps.rs"), source(51)).unwrap();
    indexes.invalidate(&root, ["steps.rs"]);
    assert_eq!(embedded(&indexes, &root), 50, "right after the edit");
    wait_for_background(&indexes, &root);
    assert_eq!(embedded(&indexes, &root), 51);
    assert_eq!(computed.load(Ordering::Relaxed), 51);
}

#[test]
fn a_pass_rests_nine_tenths_of_the_time_while_a_command_runs() {
    let dir = tempfile::tempdir().unwrap();
    let batches = 5;
    let root = workspace(dir.path(), "a", batches * EMBED_BATCH);
    let (indexes, computed) = counted();
    let _command = crate::RunningEntry::start(&root, &["build".to_string()]);
    let started = Instant::now();
    embedded(&indexes, &root);
    wait_for_background(&indexes, &root);
    let took = started.elapsed();
    assert_eq!(computed.load(Ordering::Relaxed), batches * EMBED_BATCH);
    let working = Duration::from_millis(5) * batches as u32;
    assert!(took >= working * 10, "{took:?} for {working:?} of work");
}
