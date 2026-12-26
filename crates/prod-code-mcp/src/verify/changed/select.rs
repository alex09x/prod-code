/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What of each project a change reaches: its packages, files and tests.

use super::owner::{Owner, Role, has_table, language_of, package_dir};
use super::tree::{Tree, dir_of, inside, join, name_of};
use crate::verify::plan::js_scope::is_test_file;
use std::collections::{BTreeMap, BTreeSet};

/// The part of one project that is checked.
#[derive(Debug, Default)]
pub(super) struct Selection {
    pub language: &'static str,
    pub project: String,
    /// The whole project: it was asked for, or its own manifest changed.
    pub whole: bool,
    /// Changed sources, relative to the project, that still exist: what is formatted and linted.
    pub files: BTreeSet<String>,
    /// Files that use a changed contract, relative to the project.
    pub users: BTreeSet<String>,
    /// Cargo packages by name, or Go package directories relative to the project.
    pub units: BTreeSet<String>,
    /// Cargo packages of which only integration-test files changed, with those targets.
    pub test_targets: BTreeMap<String, BTreeSet<String>>,
    /// Test files relative to the project, or Swift test targets.
    pub tests: BTreeSet<String>,
    /// The changed paths behind it.
    pub causes: BTreeSet<String>,
}

impl Selection {
    pub fn new(owner: &Owner) -> Self {
        Self {
            language: owner.language,
            project: owner.project.clone(),
            ..Self::default()
        }
    }

    /// Adds what `path` reaches. `changed` is false for a file that only uses a changed one.
    /// The answer is what it leaves open.
    pub fn add(&mut self, tree: &Tree, path: &str, role: Role, changed: bool) -> Option<String> {
        self.causes.insert(path.to_string());
        let relative = inside(path, &self.project).unwrap_or(path);
        let there = tree.has(path);
        let source = role == Role::Source || language_of(name_of(path)) == Some(self.language);
        if there && source {
            let files = if changed {
                &mut self.files
            } else {
                &mut self.users
            };
            files.insert(argument(relative));
        }
        match self.language {
            "rust" => self.add_rust(tree, path, role),
            "go" => self.add_go(tree, path, role),
            _ if role == Role::Manifest => self.add_manifest(path),
            "python" | "typescript" => {
                let tests = tests_named_after(tree, self, relative);
                self.tests.extend(tests.iter().map(|test| argument(test)));
                None
            }
            "swift" => {
                self.tests
                    .extend(swift_test_target(tree, &self.project, relative));
                None
            }
            _ => None,
        }
    }

    /// A manifest concerns its whole project. At the checkout's root that is everything, which
    /// is never taken without being asked for.
    fn add_manifest(&mut self, path: &str) -> Option<String> {
        if !self.project.is_empty() {
            self.whole = true;
        }
        (!self.whole).then(|| shared(path))
    }

    fn add_rust(&mut self, tree: &Tree, path: &str, role: Role) -> Option<String> {
        let name = name_of(path);
        let dir = dir_of(path);
        let package = package_dir(tree, dir).and_then(|dir| {
            let name = crate::verify::cargo_package_name(&tree.path(&join(dir, "Cargo.toml")))?;
            Some((dir.to_string(), name))
        });
        let is_workspace_file = dir == self.project
            && role == Role::Manifest
            && (name != "Cargo.toml"
                || tree
                    .text(path)
                    .is_none_or(|text| has_table(&text, "workspace")));
        if is_workspace_file && !self.whole {
            let alone = !tree
                .text(&join(&self.project, "Cargo.toml"))
                .is_some_and(|text| has_table(&text, "workspace"));
            return match package {
                Some((_, package)) if alone => {
                    self.units.insert(package);
                    None
                }
                _ => Some(shared(path)),
            };
        }
        let Some((package_dir, package)) = package else {
            return Some(format!("{path}: its Cargo package is not there any more"));
        };
        let in_package = inside(path, &package_dir).unwrap_or(path);
        if role == Role::Source
            && in_package.starts_with("tests/")
            && tree.has(path)
            && !self.units.contains(&package)
            && let Some(target) = test_target(tree, &package_dir, path)
        {
            self.test_targets.entry(package).or_default().insert(target);
            return None;
        }
        self.test_targets.remove(&package);
        self.units.insert(package);
        None
    }

    fn add_go(&mut self, tree: &Tree, path: &str, role: Role) -> Option<String> {
        if role == Role::Manifest {
            return self.add_manifest(path);
        }
        // Test data belongs to the package above it.
        let relative = inside(path, &self.project).unwrap_or(path);
        let mut dir = dir_of(relative);
        while !dir.is_empty() && !go_package(tree, &self.project, dir) && role == Role::Data {
            dir = dir_of(dir);
        }
        if go_package(tree, &self.project, dir) {
            self.units.insert(dir.to_string());
            return None;
        }
        Some(format!(
            "{path}: no Go file is left in its package; what imports it is not checked"
        ))
    }

    /// The packages checked with the project's tools, integration tests included.
    pub fn packages(&self) -> BTreeSet<String> {
        self.units
            .iter()
            .chain(self.test_targets.keys())
            .cloned()
            .collect()
    }
}

/// `path` as a tool takes it for a file, even when its name starts like an option.
fn argument(path: &str) -> String {
    if path.starts_with('-') {
        format!("./{path}")
    } else {
        path.to_string()
    }
}

fn shared(path: &str) -> String {
    format!(
        "{path} concerns every package of the checkout's own project; scope \"project\" checks them all"
    )
}

fn go_package(tree: &Tree, project: &str, dir: &str) -> bool {
    std::fs::read_dir(tree.path(&join(project, dir))).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().ends_with(".go"))
    })
}

/// The integration-test target `path` is, as the planner of `code_test` finds it.
pub(super) fn test_target(tree: &Tree, package: &str, path: &str) -> Option<String> {
    let mut command = vec!["--workspace".to_string()];
    crate::verify::plan::rust_test_file::narrow_rust_test_file(
        &mut command,
        &tree.path(package),
        &tree.path(path),
    )
    .ok()?;
    let at = command.iter().position(|arg| arg == "--test")?;
    command.get(at + 1).cloned()
}

/// `path` itself when it is a test, and otherwise the tests named after it.
fn tests_named_after(tree: &Tree, selection: &Selection, relative: &str) -> Vec<String> {
    let python = selection.language == "python";
    let is_test = |file: &str| {
        if python {
            let name = name_of(file);
            name.ends_with(".py") && (name.starts_with("test_") || name.ends_with("_test.py"))
        } else {
            is_test_file(file)
        }
    };
    if is_test(relative) {
        let there = tree.has(&join(&selection.project, relative));
        return there.then(|| relative.to_string()).into_iter().collect();
    }
    let name = name_of(relative);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let named_after = |file: &str| {
        let name = name_of(file);
        if python {
            name == format!("test_{stem}.py") || name == format!("{stem}_test.py")
        } else {
            [".test.", ".spec.", "_test.", "_spec."]
                .iter()
                .any(|part| name.starts_with(&format!("{stem}{part}")))
        }
    };
    tree.under(&selection.project)
        .filter(|file| is_test(file) && named_after(file))
        .filter(|file| tree.has(&join(&selection.project, file)))
        .map(str::to_string)
        .collect()
}

/// SwiftPM keeps the tests of `Sources/Core` in `Tests/CoreTests`.
fn swift_test_target(tree: &Tree, project: &str, relative: &str) -> Option<String> {
    let mut parts = relative.split('/');
    let target = match (parts.next()?, parts.next()?) {
        ("Tests", target) => target.to_string(),
        ("Sources", target) => format!("{target}Tests"),
        _ => return None,
    };
    tree.path(&join(project, &format!("Tests/{target}")))
        .is_dir()
        .then_some(target)
}
