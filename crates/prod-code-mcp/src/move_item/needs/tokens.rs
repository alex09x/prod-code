/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The names in what a macro gets, when that has no syntax of its own.

use super::attributes::told;
use crate::move_item::world::{conditions, is_test};
use ra_ap_syntax::{Edition, SyntaxKind, SyntaxNode, SyntaxToken, T};
use std::collections::BTreeSet;
use std::ops::Range;

/// A path in tokens, `a::b::take`.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::move_item) struct TokenPath {
    pub parts: Vec<String>,
    /// The places of its parts.
    pub places: Vec<usize>,
    /// It starts with `::`.
    pub is_global: bool,
    /// `$crate::take`
    pub is_of_macro: bool,
    /// The indexes of its first token and of the one behind it.
    pub start: usize,
    pub end: usize,
}

/// The tokens below `node` that are no blanks and no comments.
pub(in crate::move_item) fn tokens(node: &SyntaxNode) -> Vec<SyntaxToken> {
    let all = node.descendants_with_tokens();
    let tokens = all.filter_map(|it| it.into_token());
    tokens.filter(|it| !it.kind().is_trivia()).collect()
}

/// Whether the tokens at `index` are the two halves of a sign such as `::`, which is one in code.
fn is_double(tokens: &[SyntaxToken], index: usize, halves: [SyntaxKind; 2]) -> bool {
    let (Some(one), Some(other)) = (tokens.get(index), tokens.get(index + 1)) else {
        return false;
    };
    let is_near = one.text_range().end() == other.text_range().start();
    is_near && [one.kind(), other.kind()] == halves
}

fn is_name(token: &SyntaxToken) -> bool {
    let kind = token.kind();
    let words = [T![ident], T![crate], T![self], T![super], T![Self]];
    // `default` and `cfg` are words of the language in some places only.
    words.contains(&kind) || kind.is_contextual_keyword(Edition::CURRENT)
}

/// The number of tokens in the `::` at `index`, which is one token in code and two in a macro.
fn sign_at(tokens: &[SyntaxToken], index: usize) -> Option<usize> {
    let is_whole = tokens.get(index).is_some_and(|it| it.kind() == T![::]);
    match is_whole {
        true => Some(1),
        false => is_double(tokens, index, [T![:]; 2]).then_some(2),
    }
}

/// The paths in `tokens`, in their order.
pub(in crate::move_item) fn paths(tokens: &[SyntaxToken]) -> Vec<TokenPath> {
    let kind = |index: usize| tokens.get(index).map(|it| it.kind());
    let mut found: Vec<TokenPath> = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let before = index.checked_sub(1).and_then(kind);
        let is_behind = |half: SyntaxKind| index > 1 && is_double(tokens, index - 2, [half; 2]);
        // `a.take`, and not `0..take`
        let is_member = before == Some(T![.]) && !is_behind(T![.]);
        let is_of_macro = before == Some(T![$]);
        let is_plain_variable = is_of_macro && kind(index) != Some(T![crate]);
        if !is_name(&tokens[index]) || is_member || is_plain_variable {
            index += 1;
            continue;
        }
        let is_global = before == Some(T![::]) || is_behind(T![:]);
        let mut path = TokenPath {
            parts: Vec::new(),
            places: Vec::new(),
            is_global,
            is_of_macro,
            start: index,
            end: index,
        };
        loop {
            let token = &tokens[path.end];
            path.parts.push(token.text().to_string());
            path.places.push(token.text_range().start().into());
            path.end += 1;
            let next = sign_at(tokens, path.end).map(|it| path.end + it);
            match next.filter(|it| tokens.get(*it).is_some_and(is_name)) {
                Some(next) => path.end = next,
                None => break,
            }
        }
        index = path.end;
        found.push(path);
    }
    found
}

/// Whether the sign at `at` calls the macro whose name stands in front of it, as in `vec![1]`.
pub(super) fn is_call(tokens: &[SyntaxToken], at: usize) -> bool {
    let kind = |at: usize| tokens.get(at).map(|it| it.kind());
    kind(at) == Some(T![!]) && matches!(kind(at + 1), Some(T!['('] | T!['['] | T!['{']))
}

/// Whether the `for` in front of these tokens is that of a loop: `impl Take for Shelf` has one as well.
fn is_loop(tokens: &[SyntaxToken]) -> bool {
    let kinds = tokens.iter().map(|it| it.kind());
    let mut head = kinds.take_while(|it| !matches!(it, T!['{'] | T![;]));
    head.any(|it| it == T![in])
}

/// The indexes of the small names that something else is meant by than an item: `size` in
/// `size: 1` and `size = 1`, and where `|size|` or `let size` has declared it.
pub(super) fn declared(tokens: &[SyntaxToken]) -> BTreeSet<usize> {
    let kind = |at: usize| tokens.get(at).map(|it| it.kind());
    let (mut found, mut names) = (BTreeSet::new(), BTreeSet::new());
    let (mut is_closure, mut is_let) = (false, false);
    for (at, token) in tokens.iter().enumerate() {
        let before = at.checked_sub(1).and_then(kind);
        match token.kind() {
            T![|] if is_closure => is_closure = false,
            T![|] => {
                let is_start = before.is_none_or(|it| {
                    let is_open = [T!['('], T!['['], T!['{'], T![,], T![;], T![=], T![>]];
                    is_open.contains(&it) || matches!(it, T![move] | T![&] | T![return])
                });
                is_closure = is_start && kind(at + 1) != Some(T![|]);
            }
            T![let] => is_let = true,
            T![for] => is_let = is_loop(&tokens[at..]),
            T![=] | T![in] | T![;] => is_let = false,
            _ => {}
        }
        let is_small = |c: char| c.is_lowercase() || c == '_';
        if token.kind() != T![ident] || !token.text().starts_with(is_small) {
            continue;
        }
        let is_above = sign_at(tokens, at + 1).is_some();
        let is_below = before == Some(T![:]) || before == Some(T![::]);
        if is_above || is_below || is_call(tokens, at + 1) {
            continue;
        }
        let is_label = kind(at + 1) == Some(T![:]);
        let is_other_sign =
            is_double(tokens, at + 1, [T![=]; 2]) || is_double(tokens, at + 1, [T![=], T![>]]);
        let is_argument = kind(at + 1) == Some(T![=]) && !is_other_sign;
        if is_closure || is_let {
            names.insert(token.text().to_string());
        }
        if is_label || is_argument || names.contains(token.text()) {
            found.insert(at);
        }
    }
    found
}

/// Where the bracket at `open` closes.
fn closing(tokens: &[SyntaxToken], open: usize) -> Option<usize> {
    let mut depth = 0;
    (open..tokens.len()).find(|at| {
        match tokens[*at].kind() {
            T!['('] | T!['['] | T!['{'] => depth += 1,
            T![')'] | T![']'] | T!['}'] => depth -= 1,
            _ => {}
        }
        depth == 0
    })
}

/// What stands under `#[cfg(..)]` or `#[test]` in tokens, by the indexes of the first one and of that
/// behind it.
pub(in crate::move_item) fn conditional(
    tokens: &[SyntaxToken],
) -> Vec<(Range<usize>, Vec<String>)> {
    let kind = |at: usize| tokens.get(at).map(|it| it.kind());
    let is_attribute = |at: usize| kind(at) == Some(T![#]) && kind(at + 1) == Some(T!['[']);
    let (mut found, mut at) = (Vec::new(), 0);
    while at < tokens.len() {
        if !is_attribute(at) {
            at += 1;
            continue;
        }
        let mut attributes = Vec::new();
        while is_attribute(at) {
            let Some(end) = closing(tokens, at + 1) else {
                return found;
            };
            attributes.push(told(&tokens[at..=end]));
            at = end + 1;
        }
        let test = is_test(&attributes).then(|| "#[cfg(test)]".to_string());
        let own: Vec<String> = conditions(&attributes).cloned().chain(test).collect();
        if own.is_empty() {
            continue;
        }
        let word = |at: usize| tokens.get(at).map_or("", |it| it.text());
        let is_item = [
            "pub", "fn", "mod", "impl", "struct", "enum", "trait", "const", "static", "type",
            "async", "unsafe", "extern", "union",
        ]
        .contains(&word(at));
        // An item goes on to the end of its block, and anything else to the next sign as well.
        let mut end = at;
        while end < tokens.len() {
            match kind(end) {
                Some(T!['{']) => {
                    end = closing(tokens, end).map_or(tokens.len(), |it| it + 1);
                    break;
                }
                Some(T!['('] | T!['[']) => end = closing(tokens, end).unwrap_or(tokens.len()),
                Some(T![')'] | T![']'] | T!['}'] | T![;]) => break,
                Some(T![,]) if !is_item => break,
                _ => {}
            }
            end += 1;
        }
        found.push((at..end, own));
    }
    found
}

/// The imports in what a macro gets, each with its place.
pub(in crate::move_item) fn imports(tree: &SyntaxNode) -> Vec<(usize, String)> {
    let start = usize::from(tree.text_range().start());
    let text = tree.text().to_string();
    let words = tokens(tree).into_iter().filter(|it| it.kind() == T![use]);
    let statements = words.map(|it| {
        let at = usize::from(it.text_range().start());
        let rest = &text[at - start..];
        let end = rest.find(';').map_or(rest.len(), |it| it + 1);
        (at, rest[..end].to_string())
    });
    statements.collect()
}

/// `tokens` at the commas that are in no brackets.
pub(super) fn split(tokens: &[SyntaxToken]) -> Vec<&[SyntaxToken]> {
    let mut depth = 0;
    let is_comma = |it: &SyntaxToken| {
        match it.kind() {
            T!['('] | T!['['] | T!['{'] => depth += 1,
            T![')'] | T![']'] | T!['}'] => depth -= 1,
            _ => {}
        }
        depth == 0 && it.kind() == T![,]
    };
    tokens.split(is_comma).collect()
}

/// The names that a text of `format!` takes from around it, with their places: `LIMIT` and `WIDTH` in
/// `"{LIMIT:>WIDTH$} of {}"`.
pub(in crate::move_item) fn captured(text: &str) -> Vec<(String, usize)> {
    let is_letter = |c: char| c.is_alphanumeric() || c == '_';
    let is_name = |it: &str| {
        let is_start = |c: char| c.is_alphabetic() || c == '_';
        it.starts_with(is_start) && it.chars().all(is_letter)
    };
    let mut found = Vec::new();
    let mut rest = 0;
    while let Some(open) = text[rest..].find('{') {
        let start = rest + open + 1;
        if text[start..].starts_with('{') {
            rest = start + 1;
            continue;
        }
        let end = text[start..].find(['{', '}']);
        let end = end.map_or(text.len(), |it| start + it);
        rest = end;
        // `\u{e9}`
        if text[..start - 1].ends_with("\\u") || !text[end..].starts_with('}') {
            continue;
        }
        let inside = &text[start..end];
        let (name, how) = inside.split_once(':').unwrap_or((inside, ""));
        if is_name(name) {
            found.push((name.to_string(), start));
        }
        for (sign, _) in how.match_indices('$') {
            let before = how[..sign].trim_end_matches(is_letter).len();
            let zeros = how[before..sign].chars().take_while(|it| *it == '0');
            let before = before + zeros.count();
            if is_name(&how[before..sign]) {
                let at = start + name.len() + 1 + before;
                found.push((how[before..sign].to_string(), at));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_text_of_format_has_names() {
        for (text, expected) in [
            ("{a} {LIMIT:>4} {{x}} {0}", "a@1 LIMIT@5"),
            (
                "{x:>WIDTH$}|{:.DIGITS$}|{:0SIZE$.3}",
                "x@1 WIDTH@4 DIGITS@15 SIZE@27",
            ),
            ("{:1$} \\u{a9} {b", ""),
        ] {
            let found = super::captured(text).into_iter();
            let found = found.map(|(name, at)| {
                assert!(text[at..].starts_with(&name), "{name} in {text}");
                format!("{name}@{at}")
            });
            assert_eq!(found.collect::<Vec<_>>().join(" "), expected, "{text}");
        }
    }
}
