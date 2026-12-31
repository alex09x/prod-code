/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Which Cargo projects of a checkout share files, so that their questions go to one server.

use prod_code_protocol::shared_rust::SharedRust;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// One command asks for the project of a file many times, and each look reads all Rust sources.
const KEPT: Duration = Duration::from_secs(2);

type Known = HashMap<PathBuf, (Instant, Arc<SharedRust>)>;
static KNOWN: LazyLock<Mutex<Known>> = LazyLock::new(Mutex::default);

/// Whether `file` of the checkout at `root` is of a Cargo project that shares files with another one,
/// or lies beside a shared file. Both paths have no links in them.
pub(super) fn is_of_shared(root: &Path, file: &Path) -> bool {
    if root.join("Cargo.toml").is_file() {
        return false;
    }
    let Ok(below) = file.strip_prefix(root) else {
        return false;
    };
    let known = || KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let kept = known().get(root).cloned();
    let shared = match kept.filter(|(at, _)| at.elapsed() < KEPT) {
        Some((_, shared)) => shared,
        None => {
            let files = crate::tools::symbols::nested_projects::source_files(root);
            let files = files.filter_map(|it| Some(it.strip_prefix(root).ok()?.to_path_buf()));
            let shared = Arc::new(SharedRust::of(root, &files.collect()));
            let mut known = known();
            known.retain(|_, (at, _)| at.elapsed() < KEPT);
            known.insert(root.to_path_buf(), (Instant::now(), Arc::clone(&shared)));
            shared
        }
    };
    shared.has(below)
}
