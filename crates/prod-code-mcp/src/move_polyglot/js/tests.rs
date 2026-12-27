/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::collections::BTreeMap;

use anyhow::Result;
use prod_code_testkit::Workspace;

mod aliases;
mod alike;
mod along;
mod around;
mod loading;
mod markup;
mod neighbours;
mod new_file;
mod old_file;
mod packages;
mod problems;
mod steps;

/// What a move writes: the files that changed, and what is wrong with it.
struct Moved {
    texts: BTreeMap<String, String>,
    notes: Vec<String>,
    problems: Vec<String>,
}

const WORDS: [&str; 8] = [
    "function ",
    "function* ",
    "const ",
    "let ",
    "class ",
    "interface ",
    "type ",
    "enum ",
];

/// Moves `name` out of the first of `files`.
fn moves(files: &[(&str, &str)], name: &str, to: &str) -> Result<Moved> {
    let ws = Workspace::new(files);
    let (old, text) = files[0];
    let place = |word: &&str| Some(text.find(&format!("{word}{name}"))? + word.len());
    let at = WORDS
        .iter()
        .find_map(place)
        .or_else(|| text.find(name))
        .unwrap();
    let place = crate::signature::position_at(text, at)?;
    let plan = super::plan(&ws.root(), &ws.path(old), &ws.path(to), place)?;
    let texts = plan.texts.into_iter().map(|(file, text)| {
        let file = file.strip_prefix(ws.root()).unwrap().to_string_lossy();
        (file.replace('\\', "/"), text)
    });
    Ok(Moved {
        texts: texts.collect(),
        notes: plan.notes,
        problems: plan.problems,
    })
}

/// The same for a move that leaves nothing broken.
fn moved(files: &[(&str, &str)], name: &str, to: &str) -> BTreeMap<String, String> {
    let moved = moves(files, name, to).unwrap();
    assert_eq!(moved.problems, Vec::<String>::new(), "{:?}", moved.texts);
    moved.texts
}

/// Why a move is refused before anything is planned.
fn refused(files: &[(&str, &str)], name: &str, to: &str) -> String {
    match moves(files, name, to) {
        Ok(moved) => panic!("{:?} {:?}", moved.texts, moved.problems),
        Err(why) => format!("{why:#}"),
    }
}

/// What a move would break.
fn broken(files: &[(&str, &str)], name: &str, to: &str) -> Vec<String> {
    moves(files, name, to).unwrap().problems
}

const A: &str =
    "export function take() {\n  return 7;\n}\n\nexport function other() {\n  return 1;\n}\n";
