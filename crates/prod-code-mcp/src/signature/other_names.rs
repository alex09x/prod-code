/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Uses of a Rust item under a name of their own: `use crate::exec::pull_node_with as pull;` and
//! then `pull(…)`, or `Self` for a type. Rust Intelligence lists them with the others since 0.6.0.

use anyhow::{Context, Result};
use ra_ap_syntax::{AstNode, Edition, SourceFile, SyntaxKind, SyntaxToken, T, ast, ast::HasName};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use super::{Reference, offset_of};

/// A name as it is told by the analyzer: `r#gen` is `gen`.
fn plain(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

/// `name as other` in the tokens of a macro call, which has no syntax of its own: `cfg_if!` often
/// has a `use` in it.
fn given_in_a_macro(call: ast::TokenTree, name: &str) -> Vec<String> {
    let tokens = call
        .syntax()
        .descendants_with_tokens()
        .filter_map(|part| part.into_token());
    let tokens: Vec<SyntaxToken> = tokens.filter(|token| !token.kind().is_trivia()).collect();
    let is_given = |three: &[SyntaxToken]| {
        plain(three[0].text()) == name
            && three[1].kind() == T![as]
            && three[2].kind() == SyntaxKind::IDENT
    };
    let given = tokens.windows(3).filter(|three| is_given(three));
    given
        .map(|three| plain(three[2].text()).to_string())
        .collect()
}

/// The names that a `use … as` in `text` gives to something called `name`. One that gives it its
/// own name again, `use a::take as take;`, has no other.
fn other_names(text: &str, name: &str) -> BTreeSet<String> {
    // The parse is worth it only where one can be.
    if !text.contains(name) || !text.contains("as") {
        return BTreeSet::new();
    }
    let file = SourceFile::parse(text, Edition::CURRENT).tree();
    let trees = file.syntax().descendants().filter_map(ast::UseTree::cast);
    let calls = file.syntax().descendants().filter_map(ast::MacroCall::cast);
    let in_macros = calls.filter_map(|call| call.token_tree());
    let in_macros = in_macros.flat_map(|call| given_in_a_macro(call, name));
    let other = |tree: ast::UseTree| {
        let other = tree.rename()?.name()?;
        let mut segment = tree.path()?.segment()?;
        if segment.self_token().is_some() {
            // `a::{self as other}`.
            let list = tree.syntax().parent()?;
            let around = list.parent().and_then(ast::UseTree::cast)?;
            segment = around.path()?.segment()?;
        }
        let is_it = plain(segment.name_ref()?.text()) == name;
        is_it.then(|| plain(other.text()).to_string())
    };
    let mut others: BTreeSet<String> = trees.filter_map(other).chain(in_macros).collect();
    others.remove(name);
    others
}

/// The names that `texts` give to `name`, and the ones that these get in turn: with
/// `pub use a::take as pull;` in one file and `use b::pull as fetch;` in another one, both.
fn names_across<'t>(
    texts: impl Iterator<Item = &'t String> + Clone,
    name: &str,
) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut next = vec![name.to_string()];
    while let Some(of) = next.pop() {
        for other in texts.clone().flat_map(|text| other_names(text, &of)) {
            if other != name && names.insert(other.clone()) {
                next.push(other);
            }
        }
    }
    names
}

/// The word that starts at `at`, without the `r#` of a raw one.
fn word_at(text: &str, at: usize) -> &str {
    let rest = plain(&text[at..]);
    let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_'));
    &rest[..end.unwrap_or(rest.len())]
}

/// Whether the place at `at` in `text` is the star of a `use`, as in `use a::take::{self, *};`.
fn is_star_of_a_use(text: &str, at: usize) -> bool {
    // The parse is worth it only where one can be.
    if !text[at..].starts_with('*') {
        return false;
    }
    let file = SourceFile::parse(text, Edition::CURRENT).tree();
    let star = file.syntax().token_at_offset((at as u32).into());
    let around = star.right_biased().and_then(|star| star.parent());
    around.is_some_and(|around| ast::UseTree::can_cast(around.kind()))
}

/// The references to `name` split into those that write it and the files with ones that have
/// another name for it. Such a name goes by the line that gives it, so it needs no change when the
/// item gets another path.
pub(crate) fn split_other_names(
    refs: Vec<Reference>,
    name: &str,
) -> Result<(Vec<Reference>, BTreeSet<PathBuf>)> {
    let mut texts: BTreeMap<PathBuf, String> = BTreeMap::new();
    for (path, ..) in &refs {
        if !texts.contains_key(path) {
            let text = std::fs::read_to_string(path).with_context(|| {
                format!(
                    "cannot read {}, where the analyzer reports a use of `{name}`; nothing was \
                     planned",
                    path.display()
                )
            })?;
            texts.insert(path.clone(), text);
        }
    }
    // A file can take it over from another one that has given it the name.
    let mut names = names_across(texts.values(), name);
    // These mean the same behind the change: `super::*` in the tests of a module that moves, or
    // `use a::take::{self, *}`, which goes by the name in front of the braces, as its star does.
    names.extend(["Self", "super", "self"].map(String::from));
    let has_other = |(path, line, col): &Reference| {
        let text = &texts[path];
        offset_of(text, *line, *col)
            .is_some_and(|at| names.contains(word_at(text, at)) || is_star_of_a_use(text, at))
    };
    let (other, own): (Vec<Reference>, Vec<Reference>) = refs.into_iter().partition(has_other);
    Ok((own, other.into_iter().map(|(path, ..)| path).collect()))
}

/// Why the place at `at` in `text`, which the analyzer lists for `name`, is not one to rewrite.
pub(crate) fn not_the_name(text: &str, at: usize, name: &str) -> String {
    let word = word_at(text, at);
    if other_names(text, name).contains(word) {
        return format!(
            "a use under the name `{word}`, which a `use … as` gives `{name}`; import it as \
             `{name}` first"
        );
    }
    let is_word = word.starts_with(|c: char| c.is_alphabetic() || c == '_');
    if is_word && word != name && SyntaxKind::from_keyword(word, Edition::CURRENT).is_none() {
        // The `use` can be in a file that has none of the other places.
        return format!(
            "the analyzer places `{name}` here, and the file has `{word}`: another name for it, \
             or the file has changed"
        );
    }
    format!("the analyzer places `{name}` here, but the file says otherwise")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_use_gives_an_item_other_names() {
        let names = |text: &str| other_names(text, "take").into_iter().collect::<Vec<_>>();
        assert_eq!(names("use crate::a::take as pull;\n"), ["pull"]);
        assert_eq!(
            names("pub use a::{give as get, take as\n  pull, b::take as fetch, other};\n"),
            ["fetch", "pull"]
        );
        assert_eq!(names("use a::take::{self as taking, X as Y};"), ["taking"]);
        assert_eq!(names("fn f() { use a::take as local; local() }"), ["local"]);
        for none in [
            "use a::take;",
            "use a::take as _;",
            "// use a::take as pull;",
            "fn f() { take as fn(); }",
            "use take::other as pull;",
            "use a::take as take;",
        ] {
            assert_eq!(names(none), Vec::<String>::new(), "{none}");
        }
        assert_eq!(names("use a::take as r#gen;"), ["gen"]);
        assert_eq!(
            names("cfg_if! { if #[cfg(unix)] { use a::{take as pull, b}; } }"),
            ["pull"]
        );
    }

    #[test]
    fn places_with_another_name_are_told_apart() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, text).unwrap();
            path
        };
        let gives = file(
            "a.rs",
            "pub use b::take as pull;\nfn f() { pull(); other() }\n",
        );
        // The name comes from the other file.
        let takes = file(
            "c.rs",
            "use a::pull;\nfn g() { pull() }\nfn h() { b::take() }\n",
        );
        // The star of a use is another name, and that of an expression is none.
        let own = file(
            "d.rs",
            "impl Take { fn new() -> Self { take() } }\nfn f(a: &u8) -> u8 { *a }\n",
        );
        // One that comes from it in turn, and a raw one. Its own name is no other one, though it is
        // given with an `as`: such a line had every use left as it was.
        let chain = file(
            "e.rs",
            "use c::pull as r#gen;\nuse b::take as take;\nfn f() { r#gen() }\n",
        );
        let tests = file(
            "f.rs",
            "mod tests { use super::*; }\nuse b::take::{self, *};\n",
        );
        let refs = vec![
            (gives.clone(), 1, 12),
            (gives.clone(), 2, 10),
            (gives.clone(), 2, 18),
            (takes.clone(), 2, 10),
            (takes.clone(), 3, 13),
            (own.clone(), 1, 25),
            (own.clone(), 2, 22),
            (chain.clone(), 2, 8),
            (chain.clone(), 3, 10),
            (chain.clone(), 3, 12),
            (tests.clone(), 1, 17),
            (tests.clone(), 2, 8),
            (tests.clone(), 2, 15),
            (tests.clone(), 2, 21),
        ];
        let (left, files) = split_other_names(refs, "take").unwrap();
        assert_eq!(
            left,
            [
                (gives.clone(), 1, 12),
                (gives.clone(), 2, 18),
                (takes.clone(), 3, 13),
                (own.clone(), 2, 22),
                (chain.clone(), 2, 8),
                (tests.clone(), 2, 8),
            ],
            "what is neither the name nor another one stays to be refused"
        );
        assert_eq!(
            files.into_iter().collect::<Vec<_>>(),
            [gives, takes, own, chain, tests]
        );
        let gone = vec![(dir.path().join("gone.rs"), 1, 1)];
        assert!(split_other_names(gone, "take").is_err());
    }

    #[test]
    fn a_place_that_is_not_rewritten_says_which_name_it_has() {
        let text = "use a::take as pull;\nfn f() { pull(); other() }\n";
        let at = text.find("pull()").unwrap();
        let why = not_the_name(text, at, "take");
        assert!(why.starts_with("a use under the name `pull`"), "{why}");
        // The name comes from another file, which nobody has here.
        let at = text.find("other").unwrap();
        assert_eq!(
            not_the_name(text, at, "take"),
            "the analyzer places `take` here, and the file has `other`: another name for it, or \
             the file has changed"
        );
        for no_name in ["fn", ";"] {
            let why = not_the_name(text, text.find(no_name).unwrap(), "take");
            assert!(why.ends_with("but the file says otherwise"), "{why}");
        }
    }
}
