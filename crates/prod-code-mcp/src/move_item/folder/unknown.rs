/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The files that no `mod` line declares, as a macro does so: `mods!(build, clean)`.

use crate::move_item::callers::is_unknown;
use crate::move_item::execute::{Job, Written};
use crate::move_item::programs::shared::included_files;
use crate::signature::references;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The most files and folders that are looked through.
const MOST: usize = 50_000;

/// Such files below the roots of the crates that say the name of the module.
fn files(job: &Job) -> BTreeSet<PathBuf> {
    let graph = &job.plan.graph;
    let is_letter = |it: char| it.is_alphanumeric() || it == '_';
    let says_it = |file: &Path| {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        text.split(|it| !is_letter(it)).any(|it| it == job.name)
    };
    let nodes = graph.nodes.iter();
    let roots = nodes.filter(|it| it.module.segments.is_empty() && it.scope.start == 0);
    let folders = roots.filter_map(|it| it.file.parent());
    let mut next: Vec<PathBuf> = folders.map(Path::to_path_buf).collect();
    let (mut seen, mut found, mut count) = (BTreeSet::new(), BTreeSet::new(), 0);
    while let Some(folder) = next.pop() {
        let entries = std::fs::read_dir(&folder);
        if !seen.insert(folder) || count > MOST {
            continue;
        }
        for entry in entries.into_iter().flatten().flatten() {
            count += 1;
            let (path, name) = (entry.path(), entry.file_name());
            let name = name.to_string_lossy();
            let kind = entry.file_type();
            if kind.as_ref().is_ok_and(|it| it.is_dir()) {
                let is_apart = name == "target" || path.join("Cargo.toml").exists();
                if !is_apart && !name.starts_with('.') {
                    next.push(path);
                }
            } else if kind.is_ok_and(|it| it.is_file())
                && name.ends_with(".rs")
                && graph.of_file(&path).next().is_none()
                && says_it(&path)
            {
                found.insert(path);
            }
        }
    }
    let included = included_files(graph).into_iter().map(|(_, file)| file);
    for file in included.collect::<Vec<_>>() {
        found.remove(&file);
    }
    found
}

/// Tells of those files where the analyzer knows a use of the module. Its name stands at that column.
pub(super) async fn told(job: &Job<'_>, column: u32, written: &mut Written) {
    let files = files(job);
    if files.is_empty() {
        return;
    }
    let ask = || references(job.remote, job.root, job.file, job.line, column);
    let refs = job
        .budget
        .run_on_index("finding the uses of the module", ask);
    match refs.await {
        Ok(refs) => {
            let used: BTreeSet<PathBuf> = refs.into_iter().map(|(file, ..)| file).collect();
            let used = files.iter().filter(|it| used.contains(*it));
            let problems = used.map(|it| is_unknown(&job.called(it), &job.name));
            written.problems.extend(problems);
        }
        Err(_) => written.notes.extend(files.iter().map(|it| {
            format!(
                "{}: no `mod` line declares that file, and it says `{}`: see that this is no use of the \
                 module",
                job.called(it),
                job.name
            )
        })),
    }
}
