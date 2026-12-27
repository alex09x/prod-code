/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The uses of a Rust item that moves, at the places where the analyzer lists them.

use super::item::offset_of;
use super::rust_syntax::{range, unwrapped};
use crate::move_module::{is_self, rewrite_reference};
use ra_ap_syntax::{AstNode, Edition, ast};
use std::ops::Range;

/// A line and a column, both from 1 on.
pub(super) type Position = (u32, u32);

/// The imports of a file, with those of its inline modules and functions.
pub(super) struct Imports {
    all: Vec<Range<usize>>,
    /// Those of the module of the file itself.
    top: Vec<Range<usize>>,
    /// Where the item goes by its name because of an import at one of its places.
    scopes: Vec<Range<usize>>,
}

/// Whether `tree` brings in what is at one of `places` as it is called: `a::Kind` does, and so does
/// `a::Kind::{self, One}`.
fn brings_in(tree: &ast::UseTree, places: &[usize]) -> bool {
    let name = tree.path().and_then(|path| path.segment());
    let is_it = name.is_some_and(|name| places.contains(&range(name.syntax()).start));
    let has_self = |list: ast::UseTreeList| list.use_trees().any(|tree| is_self(&tree));
    is_it
        && tree.rename().is_none()
        && tree.star_token().is_none()
        && tree.use_tree_list().is_none_or(has_self)
}

impl Imports {
    pub fn of(text: &str, places: &[usize]) -> Self {
        let file = unwrapped(text, Edition::CURRENT).tree;
        let (mut all, mut top, mut scopes) = (Vec::new(), Vec::new(), Vec::new());
        for import in file.syntax().descendants().filter_map(ast::Use::cast) {
            let trees = import.syntax().descendants();
            let mut trees = trees.filter_map(ast::UseTree::cast);
            if trees.any(|tree| brings_in(&tree, places)) {
                scopes.extend(import.syntax().parent().map(|scope| range(&scope)));
            }
            let is_top = import.syntax().parent().as_ref() == Some(file.syntax());
            top.extend(is_top.then(|| range(import.syntax())));
            all.push(range(import.syntax()));
        }
        Self { all, top, scopes }
    }

    pub fn is_at_the_top(&self, at: usize) -> bool {
        self.top.iter().any(|import| import.contains(&at))
    }

    pub fn has(&self, at: usize) -> bool {
        self.all.iter().any(|import| import.contains(&at))
    }

    fn is_known_at(&self, at: usize) -> bool {
        self.scopes.iter().any(|scope| scope.contains(&at))
    }
}

/// The offsets of `positions` in `text`, without those that do not have `name`.
pub(super) fn places_of(text: &str, positions: &[Position], name: &str) -> Vec<usize> {
    let places = positions
        .iter()
        .filter_map(|(line, col)| offset_of(text, *line, *col));
    // `Kind19x` is another name that an import gives to `Kind19`.
    let is_word = |it: char| it.is_alphanumeric() || it == '_';
    let is_it = |at: &usize| {
        let behind = text[*at..].strip_prefix(name);
        behind.is_some_and(|it| !it.starts_with(is_word))
    };
    let mut places: Vec<usize> = places.filter(is_it).collect();
    places.sort_unstable();
    places
}

/// Where the path in front of the name at `at` starts. `at` itself for a bare name.
pub(super) fn path_start(text: &str, at: usize) -> usize {
    let path = text[..at].char_indices().rev();
    let path = path.take_while(|(_, c)| c.is_alphanumeric() || *c == '_' || *c == ':');
    path.last().map_or(at, |(start, _)| start)
}

/// The text of a file with the new path of an item that has moved.
pub(super) struct Requalified {
    pub text: String,
    /// The places that have the name alone and no import that the analyzer lists.
    pub bare: usize,
}

/// Rewrites `old::path::Name` into `new::path::Name` at the positions the analyzer reported.
///
/// An import goes on from the new path where it is, with its `pub` and its `#[cfg]`, and on a line
/// of its own when it was in a group. A reference that is spelled bare (`Name`, brought in by a
/// `use`) has nothing to requalify. The places at `kept` stay as they are, and an import there still
/// brings the name.
pub(super) fn requalify(
    text: &str,
    (positions, kept): (&[Position], &[Position]),
    name: &str,
    new_prefix: &str,
) -> Requalified {
    let places = places_of(text, positions, name);
    let all = [places.clone(), places_of(text, kept, name)].concat();
    let imports = Imports::of(text, &all);
    let path = format!("{new_prefix}::{name}");
    let mut out = text.to_string();
    let mut bare = 0;
    // From the last one on: what is in front of a place stays as it was.
    for at in places.into_iter().rev() {
        let start = path_start(text, at);
        if imports.has(at) {
            out = rewrite_reference(&out, at, &path, Edition::CURRENT).unwrap_or(out);
        } else if start != at {
            out.replace_range(start..at, &format!("{new_prefix}::"));
        } else if !imports.is_known_at(at) {
            bare += 1;
        }
    }
    Requalified { text: out, bare }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(text: &str, word: &str) -> Vec<(u32, u32)> {
        let lines = text.lines().enumerate();
        let found = lines.flat_map(|(line, content)| {
            let columns = content.match_indices(word);
            columns.map(move |(at, _)| (line as u32 + 1, at as u32 + 1))
        });
        found.collect()
    }

    /// `text` once `Kind` is in `crate::c`, with the bare places.
    fn moved(text: &str) -> (String, usize) {
        let changed = requalify(text, (&places(text, "Kind"), &[]), "Kind", "crate::c");
        (changed.text, changed.bare)
    }

    /// The name was imported once more at the top, from a module that is closed.
    #[test]
    fn an_import_that_stays_brings_the_name_to_its_scope() {
        let text = "mod tests {\n    use crate::a::Kind;\n    fn f(_: Kind) {}\n}\n";
        let all = places(text, "Kind");
        let changed = requalify(text, (&all[1..], &all[..1]), "Kind", "crate::a::c");
        assert_eq!((changed.text.as_str(), changed.bare), (text, 0));
        let changed = requalify(text, (&all[1..], &[]), "Kind", "crate::a::c");
        assert_eq!(changed.bare, 1);
    }

    /// A `pub use` in braces went private, and the other ones went away.
    #[test]
    fn an_import_goes_on_from_the_new_path_in_its_place() {
        assert_eq!(
            moved("pub use a::{Kind, Other};\nuse d::D;\nfn f(_: Kind) {}\n"),
            (
                "pub use a::{Other};\npub use crate::c::Kind;\nuse d::D;\nfn f(_: Kind) {}\n"
                    .to_string(),
                0
            )
        );
        assert_eq!(moved("pub use a::Kind;\n").0, "pub use crate::c::Kind;\n");
        assert_eq!(
            moved("#[cfg(unix)]\nuse crate::{a::Kind, b};\n").0,
            "#[cfg(unix)]\nuse crate::{b};\n#[cfg(unix)]\nuse crate::c::Kind;\n"
        );
        let (text, _) = moved("use a::{Kind::{self, One}, Kind::*, Kind as Sort};\n");
        assert_eq!(
            text,
            "use crate::c::Kind::{self, One};\nuse crate::c::Kind::*;\nuse crate::c::Kind as Sort;\n"
        );
    }

    #[test]
    fn an_inline_module_has_imports_of_its_own() {
        let inline = "mod tests {\n    use super::a::{Kind, Other};\n    fn f(_: Kind) {}\n}\n";
        let after = "mod tests {\n    use super::a::{Other};\n    use crate::c::Kind;\n    fn f(_: Kind) {}\n}\n";
        assert_eq!(moved(inline), (after.to_string(), 0));
        // That one is no import for the rest of the file.
        let text = format!("use a::*;\nfn g(_: Kind) {{}}\n{inline}");
        assert_eq!(moved(&text).1, 1);
        assert_eq!(moved("use a::Kind::{One};\nfn g(_: Kind) {}\n").1, 1);
    }
}
