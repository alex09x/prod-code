/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The targets of a Cargo package that hold the test a filter names.
//!
//! `cargo test -p app one_name` builds and links every test target of the package to run one
//! test: 167 programs for a library test of this repository. The targets are limited only for the
//! whole name of a test function, and only when the sources prove that no other target has a
//! match. A filter matches any part of a test's path, so its name may stand in names of test
//! functions and in no other name of the package: not a module, a file or an item, whose tests
//! and documentation examples would match as well.

use super::targets::{EDITION, Targets, is_root};
use super::tree::{Tree, inside, join};
use ra_ap_syntax::ast::{self, HasAttrs};
use ra_ap_syntax::{AstNode, NodeOrToken, SourceFile, SyntaxKind, SyntaxToken};
use std::collections::BTreeSet;

/// The arguments that select the targets of the package at `dir` with a match for `filter` and
/// those that the `changed` files of the package belong to. `None` when that is not certain or
/// `filter` is not the whole name of a test.
pub(super) fn target_arguments(
    tree: &Tree,
    dir: &str,
    filter: &str,
    changed: &BTreeSet<String>,
) -> Option<Vec<String>> {
    let name = filter.rsplit("::").next()?;
    let is_name = name.chars().all(|c| c.is_alphanumeric() || c == '_');
    let wanted = words(name);
    // An example in the documentation is a test named `src/a.rs - item (line 3)`.
    let is_name = is_name && wanted.contains(char::is_alphanumeric) && !"line".contains(name);
    if !is_name || !plain_targets(tree, dir) {
        return None;
    }
    let own = tree.under(dir).filter(|file| is_own(tree, dir, file));
    let own: Vec<String> = own.map(|file| join(dir, file)).collect();
    let mentions = |file: &String| tree.text(file).is_some_and(|text| text.contains(name));
    if !own.iter().any(mentions) {
        return None;
    }
    let targets = Targets::of(tree, dir)?;
    // A module may come from outside the package.
    let sources: BTreeSet<String> = own
        .into_iter()
        .chain(targets.files().map(str::to_string))
        .collect();
    let mut holders = Vec::new();
    let mut named = false;
    for file in &sources {
        // A module is named after its file or directory.
        if file.contains(name) {
            return None;
        }
        match held(&tree.text(file)?, name, &wanted)? {
            Held::Nothing => {}
            Held::Part => holders.push(file),
            Held::Name => {
                holders.push(file);
                named = true;
            }
        }
    }
    if !named {
        return None;
    }
    let mut arguments = BTreeSet::new();
    let changed = changed.iter().filter(|path| inside(path, dir).is_some());
    for file in holders.into_iter().chain(changed) {
        let made_of_it = targets.with(file);
        if made_of_it.is_empty() {
            return None;
        }
        arguments.extend(made_of_it);
    }
    // A test may start a program of its package. Cargo builds them for the test programs only.
    let programs = targets.have_programs() && !arguments.iter().any(|by| by[0] == "--test");
    (!programs).then(|| arguments.into_iter().flatten().cloned().collect())
}

/// Whether the package leaves its targets where Cargo looks for them, and tests them as usual.
/// One with `required-features` is left out by a plain run and refused when it is named. A
/// package with examples has none: Mitts builds them for the tests to start, in a run of all
/// targets.
fn plain_targets(tree: &Tree, dir: &str) -> bool {
    let manifest = tree.text(&join(dir, "Cargo.toml"));
    let Some(manifest) = manifest.and_then(|text| toml::from_str::<toml::Table>(&text).ok()) else {
        return false;
    };
    let usual = |target: &toml::Value| {
        let plain = ["test", "harness", "required-features"]
            .iter()
            .all(|key| target.get(key).is_none());
        // Many name the place where Cargo would look anyway.
        let path = target.get("path").map(toml::Value::as_str);
        plain && path.is_none_or(|path| path.is_some_and(is_root))
    };
    let targets = |key: &str| {
        let targets = manifest.get(key).and_then(toml::Value::as_array);
        targets.into_iter().flatten().all(usual)
    };
    let is_written = |key: &str| manifest.get(key).is_some();
    let automatic = manifest.get("package").is_some_and(|package| {
        // In the edition of 2015 a target that is written down keeps the others from being found.
        let edition = package.get("edition").map(toml::Value::as_str);
        let old = matches!(edition, None | Some(Some("2015")));
        !(old && (is_written("bin") || is_written("test")))
            && ["autolib", "autobins", "autotests"]
                .iter()
                .all(|key| package.get(key).is_none())
    });
    let examples = is_written("example")
        || tree
            .under(dir)
            .any(|file| file.starts_with("examples/") && file.ends_with(".rs"));
    automatic
        && !examples
        && manifest.get("lib").is_none_or(usual)
        && targets("bin")
        && targets("test")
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

/// `text` in small letters, with one `_` for whatever stands between its words, as macros write
/// the name of a test they make from a description.
fn words(text: &str) -> String {
    let mut words = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_alphanumeric() {
            words.extend(c.to_lowercase());
        } else if !words.ends_with('_') {
            words.push('_');
        }
    }
    words
}

/// What a source has of a name.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Held {
    Nothing,
    /// It is part of a test function's name.
    Part,
    /// It is a test function's name.
    Name,
}

/// Where `name` stands in `text`; `wanted` are its [`words`]. `None` when something else that a
/// test's path may contain has it, or when a macro may make a test with it.
fn held(text: &str, name: &str, wanted: &str) -> Option<Held> {
    let joins = text.contains("[<") && text.contains(">]");
    if !joins && !words(text).contains(wanted) {
        return Some(Held::Nothing);
    }
    let file = SourceFile::parse(text, EDITION).tree();
    let mut held = Held::Nothing;
    for token in file.syntax().descendants_with_tokens() {
        let NodeOrToken::Token(token) = token else {
            continue;
        };
        let concerns = match token.kind() {
            SyntaxKind::IDENT => token.text().contains(name),
            SyntaxKind::STRING => words(token.text()).contains(wanted),
            SyntaxKind::L_BRACK => joins && is_joined_name(&token),
            _ => false,
        };
        if !concerns {
            continue;
        }
        // `cases! { the_name }` between items may make a test of it, `#[test_case(1; "the name")]`
        // and `#[case::the_name(1)]` do, and `paste! { fn [<the_ $name>]() {} }` joins any name.
        // A macro in a function body makes none.
        let parent = token.parent()?;
        let in_attribute = token
            .parent_ancestors()
            .any(|a| ast::Attr::can_cast(a.kind()));
        let in_macro = ast::TokenTree::can_cast(parent.kind());
        let in_body = || {
            token
                .parent_ancestors()
                .any(|a| ast::BlockExpr::can_cast(a.kind()))
        };
        if in_attribute || in_macro && !in_body() {
            return None;
        }
        // What it declares counts, a mention does not.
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
        held = held.max(if token.text() == name {
            Held::Name
        } else {
            Held::Part
        });
    }
    Some(held)
}

/// Whether `[` opens a name that `paste!` joins: `[<read_ $kind>]`.
fn is_joined_name(open: &SyntaxToken) -> bool {
    let Some(parent) = open.parent().filter(|p| ast::TokenTree::can_cast(p.kind())) else {
        return false;
    };
    let mut inner: Vec<SyntaxKind> = parent
        .children_with_tokens()
        .map(|part| part.kind())
        .filter(|kind| *kind != SyntaxKind::WHITESPACE)
        .collect();
    inner.truncate(inner.len().saturating_sub(1));
    parent.first_token().as_ref() == Some(open)
        && inner.get(1) == Some(&SyntaxKind::L_ANGLE)
        && inner.last() == Some(&SyntaxKind::R_ANGLE)
}

/// `#[test]`, `#[tokio::test]`, `#[rstest]`, `#[test_case(..)]`.
fn is_test(function: &ast::Fn) -> bool {
    function.attrs().any(|attribute| {
        let path = attribute.path().and_then(|path| path.segment());
        path.is_some_and(|last| last.syntax().text().to_string().contains("test"))
    })
}

#[cfg(test)]
#[path = "named_test_tests.rs"]
mod tests;
