/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Whose file a path is: its language, the project that builds it, and what kind of file it is.
//! Ownership is that before the change, so a deleted or moved file still has an owner.

use super::tree::{Tree, dir_of, join, name_of, upwards};

/// The languages whose projects are verified, in the order they are reported.
pub(super) const LANGUAGES: [&str; 6] = ["rust", "go", "python", "typescript", "cpp", "swift"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    Source,
    /// A manifest, lockfile or tool configuration: it concerns the whole project.
    Manifest,
    /// Any other file kept in a project, such as test data.
    Data,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Owner {
    pub language: &'static str,
    /// The project's directory relative to the checkout, `""` for the checkout itself.
    pub project: String,
    pub role: Role,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Ownership {
    Owned(Owner),
    /// Several projects claim the file.
    Ambiguous(Vec<Owner>),
    /// The project went with this change.
    ProjectGone(Owner),
    Nobody(&'static str),
}

pub(super) fn language_of(name: &str) -> Option<&'static str> {
    Some(match name.rsplit_once('.')?.1 {
        "rs" => "rust",
        "go" => "go",
        "py" | "pyi" => "python",
        "ts" | "tsx" | "js" | "jsx" | "mts" | "cts" | "mjs" | "cjs" | "vue" | "svelte" => {
            "typescript"
        }
        "c" | "cc" | "cpp" | "cxx" | "h" | "hh" | "hpp" | "hxx" | "ipp" | "inl" => "cpp",
        "swift" => "swift",
        _ => return None,
    })
}

/// The language whose tools read a file of this name.
fn manifest_of(name: &str) -> Option<&'static str> {
    let starts = |prefixes: &[&str]| prefixes.iter().any(|prefix| name.starts_with(prefix));
    Some(match name {
        "Cargo.toml"
        | "Cargo.lock"
        | "rust-toolchain"
        | "rust-toolchain.toml"
        | "clippy.toml"
        | ".clippy.toml"
        | "rustfmt.toml"
        | ".rustfmt.toml" => "rust",
        "go.mod" | "go.sum" | "go.work" | "go.work.sum" => "go",
        "pyproject.toml" | "setup.py" | "setup.cfg" | "uv.lock" | "poetry.lock" | "Pipfile"
        | "Pipfile.lock" | "pytest.ini" | "tox.ini" | "conftest.py" | "ruff.toml"
        | ".ruff.toml" => "python",
        "package.json" | "package-lock.json" | "pnpm-lock.yaml" | "yarn.lock" | "bun.lock"
        | "bun.lockb" | "jsconfig.json" | "biome.json" | "biome.jsonc" => "typescript",
        "CMakeLists.txt" | "meson.build" | "meson_options.txt" | "Makefile" | "makefile"
        | "GNUmakefile" | ".clang-format" | ".clang-tidy" => "cpp",
        "Package.swift" | "Package.resolved" | "project.yml" | ".swiftformat" | ".swift-format"
        | ".swiftlint.yml" => "swift",
        _ if starts(&[".golangci."]) => "go",
        _ if starts(&["requirements"]) && name.ends_with(".txt") => "python",
        _ if starts(&["tsconfig"]) && name.ends_with(".json") => "typescript",
        _ if starts(&[
            ".eslintrc",
            ".prettierrc",
            "eslint.config.",
            "vitest.config.",
        ]) || starts(&["jest.config.", "prettier.config.", "vite.config."]) =>
        {
            "typescript"
        }
        _ if name.ends_with(".cmake") => "cpp",
        _ => return None,
    })
}

/// The files that make a directory a project of `language`.
fn anchors(language: &str) -> &'static [&'static str] {
    match language {
        "rust" => &["Cargo.toml"],
        "go" => &["go.mod"],
        "python" => &[
            "pyproject.toml",
            "setup.py",
            "setup.cfg",
            "requirements.txt",
            "Pipfile",
            "pytest.ini",
        ],
        "typescript" => &["package.json", "tsconfig.json", "jsconfig.json"],
        "cpp" => &[
            "CMakeLists.txt",
            "meson.build",
            "Makefile",
            "makefile",
            "GNUmakefile",
        ],
        "swift" => &["Package.swift"],
        _ => &[],
    }
}

fn is_project(tree: &Tree, language: &str, dir: &str) -> bool {
    if language == "cpp" {
        return cpp_project(tree, dir);
    }
    anchors(language)
        .iter()
        .any(|name| tree.had(&join(dir, name)))
        || language == "swift" && {
            let path = tree.path(dir);
            crate::verify::has_xcode_project(&path) || crate::verify::is_xcodegen_spec(&path)
        }
}

/// A CMake or Meson file that only adds to the one above it makes no project of its own.
fn cpp_project(tree: &Tree, dir: &str) -> bool {
    let declares = |name: &str| {
        let file = join(dir, name);
        tree.text(&file)
            .is_none_or(|text| text.contains("project(") || text.contains("project ("))
            && tree.had(&file)
    };
    let make = || {
        ["Makefile", "makefile", "GNUmakefile"]
            .iter()
            .any(|name| tree.had(&join(dir, name)))
            // Many repositories keep a Makefile of tasks. This one builds C or C++.
            && tree
                .under(dir)
                .any(|file| dir_of(file).split('/').count() <= 1 && language_of(file) == Some("cpp"))
    };
    declares("CMakeLists.txt") || declares("meson.build") || make()
}

/// The directory of the nearest project of `language` around `dir`.
fn project_of(tree: &Tree, language: &str, dir: &str) -> Option<String> {
    let nearest = upwards(dir).find(|dir| is_project(tree, language, dir))?;
    if language != "rust" {
        return Some(nearest.to_string());
    }
    // A package is built in its Cargo workspace, unless that leaves it out.
    let workspace = upwards(nearest).find(|dir| {
        let manifest = join(dir, "Cargo.toml");
        tree.text(&manifest)
            .is_some_and(|text| has_table(&text, "workspace"))
            && !crate::sync::engine::workspace::excluded_from_root_workspace(
                &tree.path(dir),
                &tree.path(nearest),
            )
    });
    Some(workspace.unwrap_or(nearest).to_string())
}

pub(super) fn has_table(manifest: &str, table: &str) -> bool {
    manifest.lines().any(|line| {
        line.trim()
            .strip_prefix('[')
            .is_some_and(|line| line.trim_start().starts_with(table))
    })
}

/// The directory of the Cargo package around `dir`.
pub(super) fn package_dir<'d>(tree: &Tree, dir: &'d str) -> Option<&'d str> {
    upwards(dir).find(|dir| tree.had(&join(dir, "Cargo.toml")))
}

pub(super) fn owner_of(tree: &Tree, path: &str) -> Ownership {
    let (dir, name) = (dir_of(path), name_of(path));
    if let Some(language) = manifest_of(name) {
        return owned(tree, language, dir, Role::Manifest);
    }
    if let Some(language) = language_of(name) {
        if language != "cpp" || project_of(tree, "cpp", dir).is_some() {
            return owned(tree, language, dir, Role::Source);
        }
        // C inside a Rust, Go or Swift package is built by that package.
        for language in ["rust", "go", "swift"] {
            if project_of(tree, language, dir).is_some() {
                return owned(tree, language, dir, Role::Data);
            }
        }
        return Ownership::Nobody("no CMake, Meson or Make project builds this file");
    }
    if name == "prod-code.toml" {
        return Ownership::Nobody("it configures prod-code; no project builds it");
    }
    if is_prose(path) {
        return Ownership::Nobody("documentation or repository settings, which no check reads");
    }
    data_owner(tree, dir)
}

fn owned(tree: &Tree, language: &'static str, dir: &str, role: Role) -> Ownership {
    let Some(project) = project_of(tree, language, dir) else {
        return match language {
            // A lone script is checked where it is.
            "python" if role == Role::Source => Ownership::Owned(Owner {
                language,
                project: dir.to_string(),
                role,
            }),
            _ => Ownership::Nobody("no project of its language holds this file"),
        };
    };
    let there = anchors(language)
        .iter()
        .any(|name| tree.has(&join(&project, name)))
        || language == "swift";
    let owner = Owner {
        language,
        project,
        role,
    };
    if there {
        Ownership::Owned(owner)
    } else {
        Ownership::ProjectGone(owner)
    }
}

/// A file no language claims belongs to the nearest project around it, if that is one.
fn data_owner(tree: &Tree, dir: &str) -> Ownership {
    for dir in upwards(dir) {
        let mut owners: Vec<Owner> = LANGUAGES
            .into_iter()
            .filter(|language| is_project(tree, language, dir))
            .filter_map(|language| match owned(tree, language, dir, Role::Data) {
                Ownership::Owned(owner) => Some(owner),
                _ => None,
            })
            .collect();
        match owners.len() {
            0 => {}
            // At the checkout's root everything has a project around it, which says little.
            _ if dir.is_empty() => {
                return Ownership::Nobody("no project but the checkout's own holds this file");
            }
            1 => return Ownership::Owned(owners.remove(0)),
            _ => return Ownership::Ambiguous(owners),
        }
    }
    Ownership::Nobody("no project holds this file")
}

fn is_prose(path: &str) -> bool {
    const PROSE: [&str; 10] = [
        "md", "mdx", "rst", "adoc", "txt", "png", "jpg", "svg", "gif", "pdf",
    ];
    let name = name_of(path);
    name.starts_with("LICENSE")
        || path.split('/').any(|part| part.starts_with('.'))
        || name
            .rsplit_once('.')
            .is_some_and(|(_, extension)| PROSE.contains(&extension))
}
