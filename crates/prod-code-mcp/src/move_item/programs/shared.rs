/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Which programs can have a file: by the folders that Cargo looks for them in, and by the files that
//! name it with `mod`, `#[path]` or `include!`.

use super::super::ownership::Graph;
use std::path::{Path, PathBuf};

/// Whether several programs can compile the file, by a look at its package and at who names it. The
/// modules of a large checkout take a second to read, and most files are of one program.
pub(super) fn may_be_shared(root: &Path, file: &Path) -> bool {
    let mut folders = file.ancestors().skip(1);
    let Some(package) = folders.find(|it| it.join("Cargo.toml").is_file()) else {
        return false;
    };
    let Ok(inside) = file.strip_prefix(package) else {
        return false;
    };
    let is_rust = |it: &PathBuf| it.extension().is_some_and(|it| it == "rs");
    let programs = |folder: PathBuf| -> Vec<PathBuf> {
        let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let entries = entries.map(|it| it.path());
        let own = entries.map(|it| match it.is_dir() {
            true => it.join("main.rs"),
            false => it,
        });
        own.filter(|it| is_rust(it) && it.is_file()).collect()
    };
    let mut parts = inside.iter();
    let first = parts.next().unwrap_or_default();
    let folder = package.join(first);
    // The module below the folder of the programs that the file is in: `common`, or `cache`.
    let below = parts.next().map(|it| Path::new(it).with_extension(""));
    let below = below.unwrap_or_default().to_string_lossy().into_owned();
    let mut roots = programs(folder.clone());
    if first == "src" {
        let manifest = std::fs::read_to_string(package.join("Cargo.toml")).unwrap_or_default();
        let is_named = |it: &PathBuf| {
            let name = it.file_name().unwrap_or_default().to_string_lossy();
            matches!(name.as_ref(), "lib.rs" | "main.rs")
                || manifest.contains(&format!("/{name}\""))
        };
        roots.retain(is_named);
        roots.extend(programs(folder.join("bin")));
    }
    let declares = |it: &&PathBuf| {
        let text = std::fs::read_to_string(it).unwrap_or_default();
        text.contains(&format!("mod {below}"))
    };
    let is_binary = below == "bin";
    if (is_binary && roots.len() > 1) || roots.iter().filter(declares).count() > 1 {
        return true;
    }
    // `#[path = "../tests/common/mod.rs"]` and `include!("cli.rs")`
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let of_folder = file.parent().and_then(|it| it.file_name());
    let folder = of_folder.unwrap_or_default().to_string_lossy();
    let signs = match name.as_ref() {
        "mod.rs" => vec![format!("{folder}/mod.rs\"")],
        name => vec![
            format!("/{name}\""),
            format!("\"{name}\""),
            format!("{folder}/mod.rs\""),
        ],
    };
    let files = crate::tools::symbols::source_files(root).filter(is_rust);
    files.into_iter().any(|it| {
        let text = std::fs::read_to_string(&it).unwrap_or_default();
        let is_one = text.contains("path = \"") || text.contains("include!(");
        is_one && signs.iter().any(|sign| text.contains(sign.as_str()))
    })
}

/// The files with `include!("other.rs")` among their items, each with that one.
pub(in super::super) fn included_files(graph: &Graph) -> Vec<(PathBuf, PathBuf)> {
    let mut found = Vec::new();
    for node in graph.nodes.iter().filter(|it| it.scope.start == 0) {
        let Some(text) = graph
            .disk
            .text(&node.file)
            .filter(|it| it.contains("include!"))
        else {
            continue;
        };
        let folder = node.file.parent().unwrap_or(&node.file);
        for (_, behind) in text
            .match_indices("include!")
            .map(|(at, it)| (at, &text[at + it.len()..]))
        {
            let name = behind.trim_start().strip_prefix('(').and_then(|it| {
                let it = it.trim_start().strip_prefix('"')?;
                it.split_once('"').map(|it| it.0)
            });
            let file = name.map(|it| super::super::ownership::normalize(&folder.join(it)));
            found.extend(file.map(|it| (node.file.clone(), it)));
        }
    }
    found
}
