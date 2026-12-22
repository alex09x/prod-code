/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The Rust and Go packages of a project that use a selected one directly.

use super::select::Selection;
use super::tree::{Tree, dir_of, join, name_of};
use std::collections::BTreeSet;

pub(super) fn dependents(tree: &Tree, selection: &Selection) -> BTreeSet<String> {
    let mut found = match selection.language {
        "rust" => cargo(tree, selection),
        "go" => go(tree, selection),
        _ => BTreeSet::new(),
    };
    found.retain(|unit| !selection.units.contains(unit));
    found
}

fn cargo(tree: &Tree, selection: &Selection) -> BTreeSet<String> {
    let changed = selection.packages();
    let mut found = BTreeSet::new();
    for file in tree.under(&selection.project) {
        if name_of(file) != "Cargo.toml" {
            continue;
        }
        let Some(manifest) = tree
            .text(&join(&selection.project, file))
            .and_then(|text| text.parse::<toml::Table>().ok())
        else {
            continue;
        };
        let name = manifest
            .get("package")
            .and_then(|package| package.get("name"))
            .and_then(toml::Value::as_str);
        if let Some(name) = name
            && uses(&manifest, &changed)
        {
            found.insert(name.to_string());
        }
    }
    found
}

/// Whether a dependency table of `manifest` names one of `packages` that lies in the checkout.
fn uses(manifest: &toml::Table, packages: &BTreeSet<String>) -> bool {
    let named = |table: &toml::Table| {
        table.iter().any(|(key, value)| {
            let name = value.get("package").and_then(toml::Value::as_str);
            let local = value.get("path").is_some() || value.get("workspace").is_some();
            local && packages.contains(name.unwrap_or(key))
        })
    };
    let tables = |of: &toml::Table| {
        ["dependencies", "dev-dependencies", "build-dependencies"]
            .iter()
            .filter_map(|name| of.get(*name)?.as_table())
            .any(&named)
    };
    tables(manifest)
        || manifest
            .get("target")
            .and_then(toml::Value::as_table)
            .is_some_and(|targets| {
                targets
                    .values()
                    .filter_map(toml::Value::as_table)
                    .any(tables)
            })
}

fn go(tree: &Tree, selection: &Selection) -> BTreeSet<String> {
    let module = tree
        .text(&join(&selection.project, "go.mod"))
        .and_then(|text| {
            text.lines()
                .find_map(|line| Some(line.trim().strip_prefix("module ")?.trim().to_string()))
        });
    let Some(module) = module else {
        return BTreeSet::new();
    };
    let imports: Vec<String> = selection
        .units
        .iter()
        .map(|unit| format!("\"{}\"", join_import(&module, unit)))
        .collect();
    let mut found = BTreeSet::new();
    let project = &selection.project;
    tree.read_each(
        |file| file.ends_with(".go") && super::tree::inside(file, project).is_some(),
        |file, text| {
            if imports.iter().any(|import| text.contains(import)) {
                let file = super::tree::inside(file, project).unwrap_or(file);
                found.insert(dir_of(file).to_string());
            }
        },
    );
    found
}

fn join_import(module: &str, unit: &str) -> String {
    if unit.is_empty() {
        module.to_string()
    } else {
        format!("{module}/{unit}")
    }
}
