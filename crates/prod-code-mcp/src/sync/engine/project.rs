/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use crate::sync::engine::detect::{engine_at, manifest_engine_at};
use crate::sync::engine::workspace::{
    excluded_from_root_workspace, is_in_dependency_dir, missing_path_is_confined_to,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The project a path belongs to inside a checkout: the nearest ancestor of `hint` (up to
/// `root`) carrying a manifest not owned by the checkout root's project. Returns the
/// engine subpath (relative, `/`-separated) and that project's engine; `(None, root engine)`
/// when the path belongs to the root project (nested crates of one Cargo workspace stay
/// with the workspace). Cargo projects that share a file have one server at the root, too.
pub fn engine_project(root: &Path, hint: &Path) -> (Option<String>, Option<&'static str>) {
    EngineProjects::new(root).project_of(hint)
}

/// [`engine_project`] for many paths of one checkout. The root's engine and what each
/// directory's manifests ask for are read once and kept, so this is for one pass over the
/// checkout and is not held between requests (#2363).
pub(crate) struct EngineProjects<'a> {
    root: &'a Path,
    canonical_root: PathBuf,
    root_engine: Option<&'static str>,
    /// Direct root detection (including its bare-source language policies), distinct from a
    /// language inferred only from a child project.
    root_project_engine: Option<&'static str>,
    manifests: HashMap<PathBuf, Option<&'static str>>,
}

impl<'a> EngineProjects<'a> {
    pub(crate) fn new(root: &'a Path) -> Self {
        Self {
            root,
            canonical_root: std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf()),
            root_engine: expected_engine(root),
            root_project_engine: engine_at(root),
            manifests: HashMap::new(),
        }
    }

    /// What [`expected_engine`] answers for the root.
    pub(crate) fn root_engine(&self) -> Option<&'static str> {
        self.root_engine
    }

    fn manifest_engine(&mut self, dir: &Path) -> Option<&'static str> {
        if let Some(engine) = self.manifests.get(dir) {
            return *engine;
        }
        let engine = manifest_engine_at(dir);
        self.manifests.insert(dir.to_path_buf(), engine);
        engine
    }

    /// What [`engine_project`] answers for `hint`.
    pub(crate) fn project_of(&mut self, hint: &Path) -> (Option<String>, Option<&'static str>) {
        let own = self.own_project_of(hint);
        // The root has one server, so one of another language keeps its place there.
        let is_free = matches!(self.root_engine, None | Some("rust"));
        let is_nested = matches!(own, (Some(_), Some("rust")));
        if is_nested && is_free && self.is_of_shared(hint) {
            return (None, Some("rust"));
        }
        own
    }

    fn is_of_shared(&self, hint: &Path) -> bool {
        let below = hint.strip_prefix(self.root).unwrap_or(hint);
        let file = self.canonical_root.join(below);
        let file = std::fs::canonicalize(&file).unwrap_or(file);
        super::shared_rust::is_of_shared(&self.canonical_root, &file)
    }

    fn own_project_of(&mut self, hint: &Path) -> (Option<String>, Option<&'static str>) {
        let root = self.root;
        let root_engine = self.root_engine;
        let root_project_engine = self.root_project_engine;
        let canonical_root = self.canonical_root.clone();
        // A caller may name a source relative to this checkout while its process runs elsewhere.
        // Resolve it against the supplied root before examining files or project manifests (#488).
        let hint = if let Ok(rel) = hint.strip_prefix(root) {
            canonical_root.join(rel)
        } else if hint.is_absolute() {
            hint.to_path_buf()
        } else {
            canonical_root.join(hint)
        };
        let mut dir = std::fs::canonicalize(&hint).unwrap_or(hint);
        let missing_path = matches!(
            std::fs::symlink_metadata(&dir),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        );
        if missing_path && !missing_path_is_confined_to(&canonical_root, &dir) {
            return (None, root_engine);
        }
        let existing_file = dir.is_file();
        let proposed_file = missing_path && engine_for_file(&dir).is_some();
        let in_nested_manifest = dir
            .ancestors()
            .take_while(|d| d.starts_with(&canonical_root) && *d != canonical_root)
            .any(|d| !is_in_dependency_dir(d) && self.manifest_engine(d).is_some());
        let file = (existing_file || proposed_file)
            .then(|| dir.clone())
            .or_else(|| {
                if dir.is_dir()
                    && !in_nested_manifest
                    && let Ok(entries) = std::fs::read_dir(&dir)
                {
                    let mut paths: Vec<PathBuf> = entries
                        .flatten()
                        .map(|entry| entry.path())
                        .filter(|path| path.is_file())
                        .collect();
                    paths.sort();
                    let mut fallback = None;
                    for path in paths {
                        if let Some(engine) = engine_for_file(&path)
                            && !matches!(
                                engine,
                                "markdown" | "yaml" | "toml" | "json" | "html" | "css"
                            )
                        {
                            if Some(engine) == root_engine {
                                return Some(path);
                            }
                            if fallback.is_none() {
                                fallback = Some(path);
                            }
                        }
                    }
                    return fallback;
                }
                None
            });
        if existing_file || proposed_file {
            dir = dir.parent().map(Path::to_path_buf).unwrap_or(dir);
        }
        let own_language = file.as_deref().and_then(engine_for_file);
        let file_dir = match own_language {
            Some("python") => outside_of_packages(&canonical_root, &dir),
            _ => dir.clone(),
        };

        while dir.starts_with(&canonical_root) && dir != canonical_root {
            if !is_in_dependency_dir(&dir)
                && let Some(engine) = self.manifest_engine(&dir)
            {
                // Same language is not the same project. A Cargo workspace answers for its
                // members; a crate it excludes belongs to no project the root analyzer loaded, so
                // it needs one of its own or every query in it comes back null.
                if Some(engine) == root_project_engine
                    && !excluded_from_root_workspace(&canonical_root, &dir)
                {
                    break;
                }
                // A file of another language inside the project (a Python script in a Swift
                // package) is none of its server's sources: it is a loose file, below (#362).
                // sourcekit-lsp does answer for the C family of a package's C targets.
                if let Some(own) = own_language
                    && own != engine
                    && !(engine == "swift" && own == "cpp")
                {
                    break;
                }
                let rel = dir
                    .strip_prefix(&canonical_root)
                    .ok()
                    .map(|r| {
                        r.components()
                            .map(|c| c.as_os_str().to_string_lossy().into_owned())
                            .collect::<Vec<_>>()
                            .join("/")
                    })
                    .filter(|r| !r.is_empty());
                return (rel, Some(engine));
            }
            match dir.parent() {
                Some(parent) => dir = parent.to_path_buf(),
                None => break,
            }
        }
        // A loose file of another language, in a directory no project of its own claims (a
        // Python script in a Rust repository), is served by its own language's engine rooted at
        // its directory, not by the root's analyzer, which has no answer for it (#247). A file at
        // the root itself stays with the root: its engine cannot be keyed apart from the root's.
        // A checkout of Python without a project file is one project: `shop/a.py` names `shop.b`.
        let is_whole = own_language == Some("python") && root_engine.is_none();
        if !is_in_dependency_dir(&file_dir)
            && !is_whole
            && let Some(own) = file.as_deref().and_then(engine_for_file)
            && Some(own) != root_engine
            && !matches!(own, "markdown" | "yaml" | "toml" | "json" | "html" | "css")
            && let Some(rel) = file_dir
                .strip_prefix(&canonical_root)
                .ok()
                .map(|r| {
                    r.components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .filter(|r| !r.is_empty())
        {
            return (Some(rel), Some(own));
        }
        (None, root_engine)
    }
}

/// The folder in which the names of the packages around `dir` start: `python` for
/// `python/shop/util`. When that is the root of the checkout, which has a project of another
/// language, the outermost package below it.
fn outside_of_packages(root: &Path, dir: &Path) -> PathBuf {
    let above = dir.ancestors().take_while(|it| *it != root);
    let is_package = |it: &&Path| it.join("__init__.py").is_file();
    let outermost = above.take_while(is_package).last();
    let outside = outermost.and_then(Path::parent).filter(|it| *it != root);
    outside.or(outermost).unwrap_or(dir).to_path_buf()
}

/// The checkout a local file outside `root` belongs to: the nearest ancestor that is a git
/// checkout, or else the nearest with a manifest the gateway keys on (as the command line picks
/// a file's checkout). `None` for a file under `root`, one that does not exist here (a path only
/// the node has), or one no checkout holds. A call about a file of a worktree inside `root` has
/// that worktree as its root already ([`crate::sync::nested_worktree`], #2402).
pub fn other_checkout(root: &Path, file: &Path) -> Option<PathBuf> {
    let canonical_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let file = std::fs::canonicalize(file).ok()?;
    if file.starts_with(&canonical_root) || is_in_dependency_dir(&file) {
        return None;
    }
    let mut manifest = None;
    for dir in file.ancestors().skip(1) {
        if is_in_dependency_dir(dir) {
            continue;
        }
        if dir.join(".git").exists() {
            return Some(dir.to_path_buf());
        }
        if manifest.is_none() && expected_engine(dir).is_some() {
            manifest = Some(dir.to_path_buf());
        }
    }
    manifest
}

/// The engine a source file's extension names, when it names one.
pub fn engine_for_file(path: &Path) -> Option<&'static str> {
    let filename = path.file_name()?.to_str()?.to_ascii_lowercase();
    if filename.starts_with("dockerfile") || filename.starts_with("containerfile") {
        return Some("dockerfile");
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if ext == "v"
        && path
            .ancestors()
            .any(|directory| directory.join("v.mod").is_file())
    {
        return Some("v");
    }
    Some(match ext.as_str() {
        "rs" => "rust",
        "go" => "go",
        "py" | "pyi" => "python",
        "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => "typescript",
        "astro" => "astro",
        "c" | "cc" | "cpp" | "cxx" | "h" | "hh" | "hpp" | "hxx" | "m" | "mm" => "cpp",
        "swift" => "swift",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "cs" => "csharp",
        "scala" | "sc" => "scala",
        "zig" => "zig",
        "php" => "php",
        "rb" => "ruby",
        "dart" => "dart",
        "ex" | "exs" => "elixir",
        "lua" => "lua",
        "hs" | "lhs" => "haskell",
        "ml" | "mli" => "ocaml",
        "clj" | "cljs" | "cljc" => "clojure",
        "jl" => "julia",
        "sh" | "bash" | "zsh" => "shell",
        "r" => "r",
        "erl" => "erlang",
        "fs" | "fsi" | "fsx" | "fsproj" => "fsharp",
        "pl" | "pm" => "perl",
        "sol" => "solidity",
        "nim" | "nimble" => "nim",
        "d" => "d",
        "f" | "for" | "f77" | "f90" | "f95" | "f03" | "f08" => "fortran",
        "sql" => "sql",
        "graphql" | "gql" => "graphql",
        "proto" => "protobuf",
        "cr" => "crystal",
        "groovy" | "gvy" => "groovy",
        "gpr" | "adb" | "ads" => "ada",
        "vsh" => "v",
        "rkt" => "racket",
        "tf" | "tofu" => "terraform",
        "nix" => "nix",
        "md" | "markdown" => "markdown",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        "json" | "jsonc" => "json",
        "html" | "htm" => "html",
        "css" | "scss" | "less" => "css",
        "svelte" => "svelte",
        "vue" => "vue",
        "asm" | "nasm" | "s" => "assembly",
        "ps1" | "psm1" | "psd1" => "powershell",
        "bzl" | "star" => "starlark",
        "hcl" => "hcl",
        "typ" => "typst",
        "wat" | "wast" => "wat",
        "sv" | "svh" => "systemverilog",
        "vhd" | "vhdl" => "vhdl",
        "bal" => "ballerina",
        "jsonnet" | "libsonnet" => "jsonnet",
        "cue" => "cue",
        _ => return None,
    })
}

pub fn expected_engine(root: &Path) -> Option<&'static str> {
    if let Some(engine) = engine_at(root) {
        return Some(engine);
    }
    // A repository often keeps its project one directory down (`project/go.mod`,
    // `server/Cargo.toml`). Look one level deep and accept the answer only when every
    // child that has a manifest agrees, so a polyglot monorepo stays "any engine".
    let mut found: Option<&'static str> = None;
    let Ok(entries) = std::fs::read_dir(root) else {
        return None;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !path.is_dir()
            || name.starts_with('.')
            || matches!(
                name.as_ref(),
                "target" | "node_modules" | "vendor" | "build" | "dist"
            )
        {
            continue;
        }
        match (manifest_engine_at(&path), found) {
            (Some(engine), None) => found = Some(engine),
            (Some(engine), Some(seen)) if engine != seen => return None,
            _ => {}
        }
    }
    found
}
