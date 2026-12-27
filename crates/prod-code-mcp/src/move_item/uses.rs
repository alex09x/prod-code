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

use super::imports::use_statements;
use super::item::offset_of;
use super::rust_syntax::range;
use crate::move_module::{is_self, rewrite_reference, without_self_of};
use ra_ap_syntax::{AstNode, Edition, SourceFile, ast};
use std::ops::Range;

/// A line and a column, both from 1 on.
pub(super) type Position = (u32, u32);

/// The imports of a file, with those of its inline modules and functions.
struct Imports {
    all: Vec<Range<usize>>,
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
    fn of(text: &str, places: &[usize]) -> Self {
        let file = SourceFile::parse(text, Edition::CURRENT).tree();
        let (mut all, mut scopes) = (Vec::new(), Vec::new());
        for import in file.syntax().descendants().filter_map(ast::Use::cast) {
            let trees = import.syntax().descendants();
            let mut trees = trees.filter_map(ast::UseTree::cast);
            if trees.any(|tree| brings_in(&tree, places)) {
                scopes.extend(import.syntax().parent().map(|scope| range(&scope)));
            }
            all.push(range(import.syntax()));
        }
        Self { all, scopes }
    }

    fn has(&self, at: usize) -> bool {
        self.all.iter().any(|import| import.contains(&at))
    }

    fn is_known_at(&self, at: usize) -> bool {
        self.scopes.iter().any(|scope| scope.contains(&at))
    }
}

/// The offsets of `positions` in `text`, without those that do not have `name`.
fn places_of(text: &str, positions: &[(u32, u32)], name: &str) -> Vec<usize> {
    let places = positions
        .iter()
        .filter_map(|(line, col)| offset_of(text, *line, *col));
    let mut places: Vec<usize> = places.filter(|at| text[*at..].starts_with(name)).collect();
    places.sort_unstable();
    places
}

/// Where the path in front of the name at `at` starts. `at` itself for a bare name.
fn path_start(text: &str, at: usize) -> usize {
    let path = text[..at].char_indices().rev();
    let path = path.take_while(|(_, c)| c.is_alphanumeric() || *c == '_' || *c == ':');
    path.last().map_or(at, |(start, _)| start)
}

/// The text of the file that an item moves into, with the uses at `positions` that name it by its
/// path, or import something of it or under another name: they take it from this file, which is
/// `module`, now. An import of the plain name at the top is dropped later.
///
/// The whole path is right in an inline module and in the body of a `macro_rules!` as well.
/// `self::` would be the module there that calls the macro.
pub(super) fn uses_of_its_own(
    text: &str,
    positions: &[(u32, u32)],
    name: &str,
    module: &str,
) -> String {
    let places = places_of(text, positions, name);
    let imports = Imports::of(text, &places);
    let at_the_top = use_statements(text);
    let path = format!("{module}::{name}");
    let mut out = text.to_string();
    // From the last one on: what is in front of a place stays as it was.
    for at in places.into_iter().rev() {
        let start = path_start(text, at);
        if imports.has(at) {
            let is_whole = text[at + name.len()..]
                .trim_start()
                .starts_with([';', ',', '}']);
            if !(is_whole && at_the_top.iter().any(|(s, e)| (*s..*e).contains(&at))) {
                out = rewrite_reference(&out, at, &path, Edition::CURRENT).unwrap_or(out);
            }
        } else if start != at {
            out.replace_range(start..at, &format!("{module}::"));
        }
    }
    without_self_of(&out, &path)
}

/// The text of a file with the new path of an item that has moved.
pub(super) struct Requalified {
    pub text: String,
    /// The places that have the name alone and no import that the analyzer lists.
    pub bare: usize,
    /// Whether such an import is at the top of the file.
    pub is_imported: bool,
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
    let is_imported = imports.scopes.iter().any(|scope| scope.contains(&0));
    Requalified {
        text: out,
        bare,
        is_imported,
    }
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

    /// `text` once `Kind` is in `crate::c`, with the bare places and whether it is imported there.
    fn moved(text: &str) -> (String, usize, bool) {
        let changed = requalify(text, (&places(text, "Kind"), &[]), "Kind", "crate::c");
        (changed.text, changed.bare, changed.is_imported)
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
                0,
                true
            )
        );
        assert_eq!(moved("pub use a::Kind;\n").0, "pub use crate::c::Kind;\n");
        assert_eq!(
            moved("#[cfg(unix)]\nuse crate::{a::Kind, b};\n").0,
            "#[cfg(unix)]\nuse crate::{b};\n#[cfg(unix)]\nuse crate::c::Kind;\n"
        );
        let (text, _, is_imported) = moved("use a::{Kind::{self, One}, Kind::*, Kind as Sort};\n");
        assert_eq!(
            text,
            "use crate::c::Kind::{self, One};\nuse crate::c::Kind::*;\nuse crate::c::Kind as Sort;\n"
        );
        assert!(is_imported);
        assert!(!moved("use a::{Kind::*, Kind as Sort};\n").2);
    }

    #[test]
    fn an_inline_module_has_imports_of_its_own() {
        let inline = "mod tests {\n    use super::a::{Kind, Other};\n    fn f(_: Kind) {}\n}\n";
        let after = "mod tests {\n    use super::a::{Other};\n    use crate::c::Kind;\n    fn f(_: Kind) {}\n}\n";
        assert_eq!(moved(inline), (after.to_string(), 0, false));
        // That one is no import for the rest of the file.
        let text = format!("use a::*;\nfn g(_: Kind) {{}}\n{inline}");
        assert_eq!(moved(&text).1, 1);
        assert_eq!(moved("use a::Kind::{One};\nfn g(_: Kind) {}\n").1, 1);
    }

    #[test]
    fn the_file_that_an_item_moves_into_goes_on_from_itself() {
        let own = |text: &str| uses_of_its_own(text, &places(text, "Kind"), "Kind", "crate::c");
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
        assert_eq!(
            own("mod t {\n    use super::a::{Kind, Other};\n}\n"),
            "mod t {\n    use super::a::{Other};\n    use crate::c::Kind;\n}\n"
        );
    }
}
