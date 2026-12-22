/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The formatter and the Swift linter a project uses. Rust and Go have one formatter each; for
//! the other languages a format check runs only what the project's own files name, since another
//! formatter's opinion of the sources is no failure of theirs.

use std::path::Path;

use super::detect::{any_exists, file_contains};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct StyleTools {
    /// `black` or `ruff`.
    pub python: Option<&'static str>,
    /// `prettier` or `biome`.
    pub js: Option<&'static str>,
    /// There is a `.clang-format` for the sources.
    pub clang_format: bool,
    /// `swiftformat` or `swift-format`.
    pub swift: Option<&'static str>,
    pub swiftlint: bool,
}

impl StyleTools {
    /// What the files of `project`, or of a directory above it up to `workspace`, name. The
    /// tools themselves look for their configuration upwards too.
    pub(crate) fn detect(project: &Path, workspace: &Path) -> Self {
        let mut dirs: Vec<&Path> = project
            .ancestors()
            .take_while(|dir| dir.starts_with(workspace))
            .collect();
        if dirs.is_empty() {
            dirs.push(project);
        }
        let first = |of: fn(&Path) -> Option<&'static str>| dirs.iter().find_map(|dir| of(dir));
        let any = |names: &[&str]| dirs.iter().any(|dir| any_exists(dir, names));
        Self {
            python: first(python),
            js: first(js),
            clang_format: any(&[".clang-format", "_clang-format"]),
            swift: first(swift),
            swiftlint: any(&[".swiftlint.yml", ".swiftlint.yaml"]),
        }
    }
}

fn python(dir: &Path) -> Option<&'static str> {
    let requires = |tool: &str| {
        ["pyproject.toml", "requirements-dev.txt", "requirements.txt"]
            .iter()
            .any(|name| file_contains(dir, name, tool))
    };
    if file_contains(dir, "pyproject.toml", "[tool.black]") || requires("black") {
        Some("black")
    } else if any_exists(dir, &["ruff.toml", ".ruff.toml"]) || requires("ruff") {
        Some("ruff")
    } else {
        None
    }
}

fn js(dir: &Path) -> Option<&'static str> {
    const PRETTIER: &[&str] = &[
        ".prettierrc",
        ".prettierrc.json",
        ".prettierrc.yml",
        ".prettierrc.yaml",
        ".prettierrc.js",
        ".prettierrc.cjs",
        ".prettierrc.mjs",
        ".prettierrc.toml",
        "prettier.config.js",
        "prettier.config.cjs",
        "prettier.config.mjs",
        "prettier.config.ts",
    ];
    if any_exists(dir, PRETTIER) || file_contains(dir, "package.json", "\"prettier\"") {
        Some("prettier")
    } else if any_exists(dir, &["biome.json", "biome.jsonc"])
        || file_contains(dir, "package.json", "\"@biomejs/biome\"")
    {
        Some("biome")
    } else {
        None
    }
}

fn swift(dir: &Path) -> Option<&'static str> {
    if dir.join(".swiftformat").is_file() {
        Some("swiftformat")
    } else if dir.join(".swift-format").is_file() {
        Some("swift-format")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_formatter_is_what_the_project_or_the_workspace_names() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let web = root.join("web");
        std::fs::create_dir_all(&web).unwrap();
        assert_eq!(StyleTools::detect(&web, root), StyleTools::default());
        std::fs::write(root.join(".clang-format"), "").unwrap();
        std::fs::write(root.join("ruff.toml"), "").unwrap();
        std::fs::write(
            web.join("package.json"),
            r#"{"devDependencies":{"prettier":"3"}}"#,
        )
        .unwrap();
        let style = StyleTools::detect(&web, root);
        assert_eq!((style.python, style.js), (Some("ruff"), Some("prettier")));
        assert!(style.clang_format && !style.swiftlint);
        assert_eq!(StyleTools::detect(root, root).js, None);
    }
}
