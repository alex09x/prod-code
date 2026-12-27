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

mod around;
mod modules;
mod names;
mod new_file;
mod notes;
mod old_file;
mod place;
mod problems;
mod stars;
mod ties;

/// What a move writes: the files that changed, and what is wrong with it.
struct Moved {
    texts: BTreeMap<String, String>,
    problems: Vec<String>,
    notes: Vec<String>,
    known: Vec<String>,
}

/// Moves `name` out of the first of `files`.
fn moves(files: &[(&str, &str)], name: &str, to: &str) -> Result<Moved> {
    let ws = Workspace::new(files);
    let (old, text) = files[0];
    let place = |word: &&str| {
        let whole = format!("{word}{name}");
        let is_line = |at: &usize| *at == 0 || text.as_bytes()[at - 1] == b'\n' || !word.is_empty();
        let mut places = text.match_indices(&whole).map(|(at, _)| at);
        Some(places.find(is_line)? + word.len())
    };
    let words = ["def ", "class ", ""];
    let at = words.iter().find_map(place);
    let at = at.or_else(|| text.find(name)).unwrap();
    let place = crate::signature::position_at(text, at)?;
    let plan = super::plan(&ws.root(), &ws.path(old), &ws.path(to), place)?;
    let texts = plan
        .texts
        .into_iter()
        .filter(|(file, text)| std::fs::read_to_string(file).ok().as_ref() != Some(text));
    let texts = texts.map(|(file, text)| {
        let file = file.strip_prefix(ws.root()).unwrap().to_string_lossy();
        (file.replace('\\', "/"), text)
    });
    Ok(Moved {
        texts: texts.collect(),
        problems: plan.problems,
        notes: plan.notes,
        known: plan.known.into_iter().collect(),
    })
}

/// The same for a move that leaves nothing broken.
fn moved(files: &[(&str, &str)], name: &str, to: &str) -> BTreeMap<String, String> {
    let moved = moves(files, name, to).unwrap();
    assert_eq!(moved.problems, Vec::<String>::new(), "{:?}", moved.texts);
    moved.texts
}

/// `b` once `take` has come there from `a`.
fn gets(a: &str, b: &str) -> String {
    let files = [
        ("shop/a.py", a),
        ("shop/b.py", b),
        ("shop/c.py", "x = 1\ny = 2\n"),
        PACKAGE,
    ];
    moved(&files, "take", "shop/b.py")
        .remove("shop/b.py")
        .unwrap()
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

const A: &str = "def take():\n    return 7\n\n\ndef other():\n    return 1\n";
const OTHER: &str = "def other():\n    return 1\n";
const PACKAGE: (&str, &str) = ("shop/__init__.py", "");
