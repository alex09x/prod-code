/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! The files of a checkout that a move in Python reads.

use std::io::Read;
use std::path::{Path, PathBuf};

/// The files below a folder that matter, without what git ignores and the environments of Python.
#[derive(Default)]
pub(super) struct Sources {
    pub scripts: Vec<PathBuf>,
    /// The settings of a project, which can name what a command starts.
    pub settings: Vec<PathBuf>,
}

/// Whether `file` can start something of a Python module, as `pyproject.toml` and `Dockerfile` do.
fn is_settings(file: &Path) -> bool {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let ending = file.extension().unwrap_or_default().to_string_lossy();
    let endings = [
        "toml", "cfg", "ini", "yml", "yaml", "sh", "service", "conf", "mk", "ipynb",
    ];
    let names = [
        "Dockerfile",
        "Containerfile",
        "Procfile",
        "Makefile",
        "justfile",
    ];
    endings.contains(&&*ending) || names.iter().any(|it| name.starts_with(it))
}

/// Whether an import can lead to `file`.
pub(super) fn is_module(file: &Path) -> bool {
    file.extension().is_some_and(|it| it == "py" || it == "pyi")
}

/// Whether `file` is a program without an ending, `#!/usr/bin/env python3`.
fn is_program(file: &Path) -> bool {
    let mut start = [0; 64];
    let mut read = |file: &Path| std::fs::File::open(file)?.read(&mut start);
    let is_plain = file.extension().is_none();
    let Some(count) = is_plain.then(|| read(file).ok()).flatten() else {
        return false;
    };
    let first = String::from_utf8_lossy(&start[..count]);
    let first = first.lines().next().unwrap_or_default();
    first.starts_with("#!") && first.contains("python")
}

pub(super) fn sources(root: &Path) -> Sources {
    let is_own = |entry: &ignore::DirEntry| {
        let is_dir = entry.file_type().is_some_and(|it| it.is_dir());
        let name = entry.file_name();
        let is_other = || {
            let path = entry.path();
            path.join("pyvenv.cfg").is_file() || path.join(".git").symlink_metadata().is_ok()
        };
        let names = [".git", "node_modules", "site-packages", "__pycache__"];
        !is_dir || entry.depth() == 0 || !(names.iter().any(|it| name == *it) || is_other())
    };
    let walk = ignore::WalkBuilder::new(root)
        .hidden(false)
        .filter_entry(is_own)
        .sort_by_file_name(|a, b| a.cmp(b))
        .build();
    let files = walk.flatten().map(ignore::DirEntry::into_path);
    let mut found = Sources::default();
    for file in files.filter(|it| it.is_file()) {
        if is_module(&file) || is_program(&file) {
            found.scripts.push(file);
        } else if is_settings(&file) {
            found.settings.push(file);
        }
    }
    found
}
