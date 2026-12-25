/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The targets of a Cargo package that hold a test named by a filter.
//!
//! `cargo test -p app one_name` builds and links every test target of the package to run one
//! test: 167 programs for a library test of this repository. The targets are limited only when
//! the sources prove that no other one has a match. A filter matches any part of a test's path,
//! so its name may stand in names of test functions and in no other name of the package: not a
//! module, a file or an item, whose tests and documentation examples would match as well.

use super::select::test_target;
use super::tree::{Tree, inside, join, name_of};
use ra_ap_syntax::ast::{self, HasAttrs, HasName};
use ra_ap_syntax::{AstNode, Edition, SourceFile, SyntaxKind, SyntaxNode};
use std::collections::{BTreeMap, BTreeSet};

/// The arguments that select the targets of the package at `dir` with a match for `filter`, or
/// `None` when that is not certain or there is none.
pub(super) fn target_arguments(tree: &Tree, dir: &str, filter: &str) -> Option<Vec<String>> {
    let name = filter.rsplit("::").next()?;
    let is_name = name.chars().all(|c| c.is_alphanumeric() || c == '_');
    if name.is_empty() || !is_name || !plain_targets(tree, dir) {
        return None;
    }
    let sources: Vec<&str> = tree
        .under(dir)
        .filter(|file| is_own(tree, dir, file))
        .collect();
    let mut holders = BTreeSet::new();
    for file in &sources {
        // A module is named after its file or directory.
        if file.contains(name) {
            return None;
        }
        let text = tree.text(&join(dir, file))?;
        if text.contains(name) && only_tests_have(&text, name)? {
            holders.insert(*file);
        }
    }
    let mut arguments = BTreeSet::new();
    for file in holders {
        arguments.extend(targets_of(tree, dir, file)?);
    }
    (!arguments.is_empty()).then(|| arguments.into_iter().flatten().collect())
}

/// Whether the package leaves its targets where Cargo looks for them, and tests them as usual.
fn plain_targets(tree: &Tree, dir: &str) -> bool {
    let manifest = tree.text(&join(dir, "Cargo.toml"));
    let Some(manifest) = manifest.and_then(|text| toml::from_str::<toml::Table>(&text).ok()) else {
        return false;
    };
    let usual = |target: &toml::Value| {
        ["path", "test", "harness"]
            .iter()
            .all(|key| target.get(key).is_none())
    };
    let targets = |key: &str| {
        let targets = manifest.get(key).and_then(toml::Value::as_array);
        targets.into_iter().flatten().all(usual)
    };
    let automatic = manifest.get("package").is_some_and(|package| {
        ["autolib", "autobins", "autotests"]
            .iter()
            .all(|key| package.get(key).is_none())
    });
    automatic && manifest.get("lib").is_none_or(usual) && targets("bin") && targets("test")
}

/// A Rust source of the package itself and not of one nested in it.
fn is_own(tree: &Tree, dir: &str, file: &str) -> bool {
    let nested = std::path::Path::new(file)
        .ancestors()
        .skip(1)
        .take_while(|above| !above.as_os_str().is_empty())
        .any(|above| tree.has(&join(dir, &format!("{}/Cargo.toml", above.display()))));
    file.ends_with(".rs") && !nested
}

/// Whether `name` is part of a test function's name in `text`. `None` when something else that a
/// test's path may contain has it too, or a macro may give it to a test.
fn only_tests_have(text: &str, name: &str) -> Option<bool> {
    let file = SourceFile::parse(text, Edition::CURRENT).tree();
    let mut held = false;
    for token in file.syntax().descendants_with_tokens() {
        let Some(token) = token.into_token() else {
            continue;
        };
        if token.kind() != SyntaxKind::IDENT || !token.text().contains(name) {
            continue;
        }
        let parent = token.parent()?;
        // `cases! { the_name }` between items may make a test of it, and so may an attribute like
        // `#[case::the_name(..)]`. A macro in a function body makes none.
        if token
            .parent_ancestors()
            .any(|above| ast::Attr::can_cast(above.kind()))
        {
            return None;
        }
        if ast::TokenTree::can_cast(parent.kind()) {
            let mut above = token.parent_ancestors();
            if above.any(|above| ast::BlockExpr::can_cast(above.kind())) {
                continue;
            }
            return None;
        }
        // The name of what it declares, and not a mention of it.
        if !ast::Name::can_cast(parent.kind()) {
            continue;
        }
        let declared = parent.parent()?;
        if ast::IdentPat::can_cast(declared.kind()) {
            continue;
        }
        if !ast::Fn::cast(declared).is_some_and(|function| is_test(&function)) {
            return None;
        }
        held = true;
    }
    Some(held)
}

/// `#[test]`, `#[tokio::test]`, `#[rstest]`, `#[test_case(..)]`.
fn is_test(function: &ast::Fn) -> bool {
    function.attrs().any(|attribute| {
        let path = attribute.path().and_then(|path| path.segment());
        path.is_some_and(|last| last.syntax().text().to_string().contains("test"))
    })
}

/// The arguments for the targets that compile `file`.
fn targets_of(tree: &Tree, dir: &str, file: &str) -> Option<Vec<Vec<String>>> {
    let there = |path: &str| tree.has(&join(dir, path));
    let library = vec!["--lib".to_string()];
    let programs = vec!["--bins".to_string()];
    if file == "src/main.rs" || file.starts_with("src/bin/") {
        return Some(vec![programs]);
    }
    if file.starts_with("src/") {
        return match (there("src/lib.rs"), there("src/main.rs")) {
            (true, false) => Some(vec![library]),
            // Either of them may declare the module.
            (true, true) => Some(vec![library, programs]),
            (false, true) => Some(vec![programs]),
            (false, false) => None,
        };
    }
    inside(file, "tests")?;
    let roots: BTreeMap<&str, String> = tree
        .under(dir)
        .filter(|path| {
            let depth = path.matches('/').count();
            path.starts_with("tests/")
                && (depth == 1 && path.ends_with(".rs") || depth == 2 && name_of(path) == "main.rs")
        })
        .filter_map(|path| Some((path, test_target(tree, dir, &join(dir, path))?)))
        .collect();
    let holding: Vec<Vec<String>> = roots
        .iter()
        .filter(|(root, _)| modules_from(tree, dir, root).contains(file))
        .map(|(_, name)| vec!["--test".to_string(), name.clone()])
        .collect();
    (!holding.is_empty()).then_some(holding)
}

/// The files that the test program at `root` is made of, found by its `mod` declarations.
fn modules_from(tree: &Tree, dir: &str, root: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::from([root.to_string()]);
    let mut open = vec![(root.to_string(), true)];
    while let Some((file, is_root)) = open.pop() {
        let Some(text) = tree.text(&join(dir, &file)) else {
            continue;
        };
        let folder = file.rsplit_once('/').map_or("", |(folder, _)| folder);
        let stem = name_of(&file).trim_end_matches(".rs");
        // `a/mod.rs` and a target's root have their modules beside them, `a/b.rs` in `a/b/`.
        let below = if is_root || stem == "mod" {
            folder.to_string()
        } else {
            join(folder, stem)
        };
        for (name, path) in declared_modules(&text) {
            let candidates = match path {
                Some(path) => vec![join(folder, &path)],
                None => vec![
                    join(&below, &format!("{name}.rs")),
                    join(&below, &format!("{name}/mod.rs")),
                ],
            };
            for candidate in candidates.iter().filter_map(|path| normal(path)) {
                if tree.has(&join(dir, &candidate)) && found.insert(candidate.clone()) {
                    open.push((candidate, false));
                }
            }
        }
    }
    found
}

/// Every `mod name;` of a file, with its `#[path = ".."]`.
fn declared_modules(text: &str) -> Vec<(String, Option<String>)> {
    let file = SourceFile::parse(text, Edition::CURRENT).tree();
    let declared = file.syntax().descendants().filter_map(ast::Module::cast);
    declared
        .filter(|module| module.item_list().is_none())
        .filter_map(|module| Some((module.name()?.text().to_string(), path_of(module.syntax()))))
        .collect()
}

fn path_of(module: &SyntaxNode) -> Option<String> {
    let attributes = module.children().filter_map(ast::Attr::cast);
    attributes
        .map(|attribute| attribute.syntax().text().to_string())
        .filter(|text| {
            text.trim_start_matches("#[")
                .trim_start()
                .starts_with("path")
        })
        .find_map(|text| Some(text.split('"').nth(1)?.to_string()))
}

/// `a/../b` as `b`. `None` when it leaves the package.
fn normal(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

#[cfg(test)]
#[path = "named_test_tests.rs"]
mod tests;
