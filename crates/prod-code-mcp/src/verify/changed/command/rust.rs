/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Rust commands: limited to packages, and a test run to the targets that a filter needs.

use super::super::named_test::target_arguments;
use super::super::owner::package_dir;
use super::super::select::Selection;
use super::super::tree::{Tree, dir_of, join};
use super::{Command, Commands, nothing, one, replace, vec};
use crate::verify::plan::strs;
use crate::verify::types::VerifyKind;

pub(super) fn rust(
    tree: &Tree,
    selection: &Selection,
    kind: VerifyKind,
    base: Vec<String>,
    filter: Option<&str>,
) -> Commands {
    if selection.whole {
        return Ok(vec![one(base, "workspace", vec![])]);
    }
    let packages = |names: Vec<String>| names.into_iter().flat_map(|name| ["-p".to_string(), name]);
    let mark = if kind == VerifyKind::Format {
        "--all"
    } else {
        "--workspace"
    };
    let limited = |names: Vec<String>, extra: Vec<String>| {
        let mut argv = base.clone();
        replace(&mut argv, mark, packages(names).chain(extra));
        argv
    };
    if selection.packages().is_empty() {
        return Err(nothing("no package of this workspace was selected"));
    }
    if kind != VerifyKind::Test {
        let names = vec(&selection.packages());
        return Ok(vec![one(limited(names.clone(), vec![]), "package", names)]);
    }
    let mut commands = Vec::new();
    if !selection.units.is_empty() {
        let names = vec(&selection.units);
        let targets = filter.and_then(|name| only_targets(tree, selection, name));
        let whole = one(vec![], "package", names.clone());
        commands.push(match targets {
            Some(targets) => Command {
                argv: limited(names, targets.clone()),
                extent: "test target",
                tests: targets.into_iter().filter(|arg| arg != "--test").collect(),
                by_filter: true,
                ..whole
            },
            None => Command {
                argv: limited(names, vec![]),
                ..whole
            },
        });
    }
    for (package, targets) in &selection.test_targets {
        let tests = targets
            .iter()
            .flat_map(|name| strs(&["--test", name]))
            .collect();
        commands.push(Command {
            tests: vec(targets),
            ..one(
                limited(vec![package.clone()], tests),
                "test target",
                vec![package.clone()],
            )
        });
    }
    Ok(commands)
}

/// The targets of the one selected package that hold the test a filter names or a changed file,
/// when the sources prove that the others hold no such test.
fn only_targets(tree: &Tree, selection: &Selection, filter: &str) -> Option<Vec<String>> {
    let [package] = &vec(&selection.units)[..] else {
        return None;
    };
    let dir = selection.causes.iter().find_map(|path| {
        let dir = package_dir(tree, dir_of(path))?;
        let name = crate::verify::cargo_package_name(&tree.path(&join(dir, "Cargo.toml")))?;
        (name == *package).then_some(dir)
    })?;
    target_arguments(tree, dir, filter, &selection.causes)
}
