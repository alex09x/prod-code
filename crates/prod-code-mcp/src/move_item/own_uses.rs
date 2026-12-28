/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The uses of a Rust item in the file that gets it, which take it from there from then on.

use super::arrive::Shape;
use super::execute::Job;
use super::needs::names;
use super::rust_syntax::{item_at, range, unwrapped};
use super::uses::{Imports, Position, path_start, places_of};
use super::whole::callers;
use super::world::MACRO;
use crate::move_module::{rewrite_reference, without_self_of};
use crate::signature::position_at;
use anyhow::Result;
use ra_ap_syntax::{AstNode, Edition, SyntaxKind};
use std::collections::BTreeSet;
use std::ops::Range;

/// The text of the new file without a path to the old place of the item.
pub(super) fn text(job: &Job) -> Result<String> {
    let plan = job.plan;
    let text = plan.target_text.clone();
    let there = job.refs.iter().filter(|(path, ..)| path == job.target);
    let mut there: Vec<Position> = there.map(|(_, line, col)| (*line, *col)).collect();
    let shape = text.contains(&job.name).then(|| shape(job)).flatten();
    // `crate::five!` is right wherever that stands.
    if shape.is_some_and(|it| it.is_exported) {
        return Ok(text);
    }
    // The analyzer does not know the code that is for other builds.
    there.extend(shape.iter().flat_map(|it| named(job, *it, &text)));
    if there.is_empty() {
        return Ok(text);
    }
    there.sort_unstable();
    there.dedup();
    let module = plan.graph.caller_spelling(&plan.to, &plan.to)?;
    // Another macro of the name can stand before the code, and a path leads to the right one.
    let is_macro = shape.is_some_and(|it| it.kinds == MACRO);
    let how = match shape.is_some_and(|it| it.is_constant) {
        _ if is_macro => Alone::Never,
        true => Alone::InPatterns,
        false => Alone::InCode,
    };
    Ok(uses_of_its_own(&text, &there, (&job.name, how), &module))
}

/// The places in the `text` of the new file that name the item by a path, or import it.
fn named(job: &Job, shape: Shape, text: &str) -> Vec<Position> {
    let places = callers(job, (shape, &[]), None).named_in(&job.plan.to[0]);
    let places = places
        .into_iter()
        .filter_map(|it| position_at(text, it).ok());
    places.collect()
}

/// What the name of the item is in its old module.
fn shape(job: &Job) -> Option<Shape> {
    let world = job.plan.before();
    let owner = &job.plan.from[0];
    let mut places = world
        .places(&owner.identity, &owner.module.segments)
        .into_iter();
    let old = places.find(|it| it.file.owner.file == job.file)?;
    let end = range(&item_at(
        job.source,
        job.line,
        Some(&job.name),
        job.edition,
    )?)
    .end;
    let mut items = old.scope().items.iter();
    items.find(|it| it.span.end == end).map(Shape::of)
}

/// Where the file can go by the name of the item alone.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Alone {
    Never,
    InCode,
    /// Also in a pattern, as with a constant.
    InPatterns,
}

/// The text of the file that an item moves into, with the uses at `positions` that name it by its
/// path, or import something of it or under another name: they take it from this file, which is
/// `module`, now. An import of the plain name at the top is dropped later.
///
/// The code of the file itself has it by its name. The whole path is right in an inline module and in
/// the body of a `macro_rules!` as well. `self::` would be the module there that calls the macro.
pub(super) fn uses_of_its_own(
    text: &str,
    positions: &[Position],
    (name, how): (&str, Alone),
    module: &str,
) -> String {
    let places = places_of(text, positions, name);
    let imports = Imports::of(text, &places);
    let path = format!("{module}::{name}");
    let by_path = places.iter().copied().filter(|it| !imports.has(*it));
    let alone = match how {
        Alone::Never => BTreeSet::new(),
        _ => alone(text, (name, how == Alone::InPatterns), by_path),
    };
    let mut out = text.to_string();
    // From the last one on: what is in front of a place stays as it was.
    for at in places.into_iter().rev() {
        let start = path_start(text, at);
        if imports.has(at) {
            let is_whole = text[at + name.len()..]
                .trim_start()
                .starts_with([';', ',', '}']);
            if !(is_whole && imports.is_at_the_top(at)) {
                out = rewrite_reference(&out, at, &path, Edition::CURRENT).unwrap_or(out);
            }
        } else if alone.contains(&at) {
            out.replace_range(start..at, "");
        } else if start != at {
            out.replace_range(start..at, &format!("{module}::"));
        }
    }
    without_self_of(&out, &path)
}

/// Those of the `places` where the name alone means the item: in the module of the file itself, where
/// no variable has the name. A constant in a pattern is none.
fn alone(
    text: &str,
    (name, is_constant): (&str, bool),
    places: impl Iterator<Item = usize>,
) -> BTreeSet<usize> {
    let tree = unwrapped(text, Edition::CURRENT).tree;
    let is_inner = |it: &SyntaxKind| {
        matches!(
            it,
            SyntaxKind::MODULE | SyntaxKind::MACRO_RULES | SyntaxKind::MACRO_DEF
        )
    };
    let inner = tree
        .syntax()
        .descendants()
        .filter(|it| is_inner(&it.kind()));
    let inner: Vec<Range<usize>> = inner.map(|it| range(&it)).collect();
    // The text as it would be, and where it has the name then.
    let (mut plain, mut done, mut found) = (String::new(), 0, Vec::new());
    for at in places.filter(|at| !inner.iter().any(|it| it.contains(at))) {
        let start = path_start(text, at);
        if start < done || start == at || text[..start].ends_with('$') {
            continue;
        }
        plain.push_str(&text[done..start]);
        found.push((at, plain.len()));
        done = at;
    }
    plain.push_str(&text[done..]);
    let tree = unwrapped(&plain, Edition::CURRENT).tree;
    let used = names(tree.syntax(), &|it| is_constant && it == name).used;
    let used = used.into_iter();
    let used = used.filter(|it| it.parts[0] == name);
    let free: BTreeSet<usize> = used.map(|it| it.places[0]).collect();
    let found = found.into_iter().filter(|(_, it)| free.contains(it));
    found.map(|(at, _)| at).collect()
}

#[cfg(test)]
mod tests {
    use super::{Alone, uses_of_its_own};

    fn places(text: &str, word: &str) -> Vec<(u32, u32)> {
        let lines = text.lines().enumerate();
        let found = lines.flat_map(|(line, content)| {
            let columns = content.match_indices(word);
            columns.map(move |(at, _)| (line as u32 + 1, at as u32 + 1))
        });
        found.collect()
    }

    #[test]
    fn the_file_that_an_item_moves_into_goes_on_from_itself() {
        let own = |text: &str| {
            uses_of_its_own(
                text,
                &places(text, "Kind"),
                ("Kind", Alone::InCode),
                "crate::c",
            )
        };
        for plain in [
            "use a::Kind;\n",
            "pub use a::{Kind, Other};\n",
            "use a::{Other, Kind};\n",
        ] {
            assert_eq!(own(plain), plain, "that one is dropped later");
        }
        assert_eq!(
            own("use a::Kind::{self, One};\nuse d::D;\n"),
            "use crate::c::Kind::{One};\nuse d::D;\n"
        );
        assert_eq!(
            own("use a::{Kind::{One, self}, Other};\nuse a::Kind::*;\n"),
            "use a::{Other};\nuse crate::c::Kind::{One};\nuse crate::c::Kind::*;\n"
        );
        assert_eq!(own("use a::Kind::{self};\nfn f() {}\n"), "\nfn f() {}\n");
        assert_eq!(own("fn f(_: a::Kinds) {}\n"), "fn f(_: a::Kinds) {}\n");
        assert_eq!(
            own("mod t {\n    use super::a::{Kind, Other};\n}\n"),
            "mod t {\n    use super::a::{Other};\n    use crate::c::Kind;\n}\n"
        );
    }

    #[test]
    fn a_variable_of_the_name_leaves_the_path_there() {
        let text = "fn f(take: u8) -> u8 { a::take(take) }\nfn g() -> u8 { a::take(1) }\nmod t { fn h() { a::take(2) } }\n";
        let own = uses_of_its_own(
            text,
            &places(text, "take"),
            ("take", Alone::InCode),
            "crate::c",
        );
        assert_eq!(
            own,
            "fn f(take: u8) -> u8 { crate::c::take(take) }\nfn g() -> u8 { take(1) }\nmod t { fn h() { crate::c::take(2) } }\n"
        );
    }
}
