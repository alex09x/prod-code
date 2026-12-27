/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! The types in the comments of JavaScript: `@param {Cart} cart`. A compiler that checks such files
//! needs the names in them, and an editor shows them.

use std::collections::BTreeSet;
use std::ops::Range;

use super::read::{Source, range};

/// The names in the types of the comments where `is_there` says so. In TypeScript nobody reads them.
pub(super) fn names_in_docs(source: &Source, is_there: impl Fn(usize) -> bool) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    if source.is_typed {
        return names;
    }
    let comments = source.program.comments.iter().map(|it| range(it.span));
    for comment in comments.filter(|it| is_there(it.start)) {
        let text = &source.program.source_text[comment];
        if text.starts_with("/**") {
            types_in(text).for_each(|it| names_in(&text[it], &mut names));
        }
    }
    names
}

/// The places of `{…}` behind a tag.
fn types_in(text: &str) -> impl Iterator<Item = Range<usize>> {
    let tags = text.match_indices('@').map(|(at, _)| at);
    tags.filter_map(|at| {
        let line = text[at..].lines().next()?;
        let open = line.find('{').map(|it| at + it)?;
        let mut depth = 0;
        let end = text[open..].char_indices().find(|(_, c)| {
            depth += match c {
                '{' => 1,
                '}' => -1,
                _ => 0,
            };
            depth == 0
        })?;
        Some(open + 1..open + end.0)
    })
}

fn names_in(text: &str, names: &mut BTreeSet<String>) {
    let is_part = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut at = 0;
    let mut quote = None;
    while let Some(c) = text[at..].chars().next() {
        if quote.is_some() || matches!(c, '"' | '\'') {
            quote = match quote {
                Some(open) if open == c => None,
                None => Some(c),
                open => open,
            };
            at += c.len_utf8();
            continue;
        }
        if !is_part(c) {
            at += c.len_utf8();
            continue;
        }
        let end = text[at..].find(|c: char| !is_part(c));
        let end = end.map_or(text.len(), |it| at + it);
        // `b` of `a.b`, and the key of `{ b: number }`.
        let is_member = text[..at].trim_end().ends_with('.');
        let is_key = text[end..]
            .trim_start()
            .trim_start_matches('?')
            .starts_with(':');
        if !(is_member || is_key || c.is_ascii_digit()) {
            names.insert(text[at..end].to_string());
        }
        at = end;
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::move_polyglot::js::read::read;

    #[test]
    fn the_types_of_a_comment_have_names() {
        let names = |comment: &str, file: &str| {
            let text = format!("/**\n * {comment}\n */\nfunction take() {{}}\n");
            let names = read(&text, Path::new(file), |source| {
                names_in_docs(source, |_| true)
            });
            let names: Vec<String> = names.unwrap().into_iter().collect();
            names.join(" ")
        };
        for (comment, found) in [
            ("@param {Cart} cart - A {Shop}.", "Cart"),
            ("@param {Array<Cart | null>} [carts=[]]", "Array Cart null"),
            ("@returns {{ cart: Cart, of?: shop.Shop }}", "Cart shop"),
            ("@type {import(\"./types.js\").Cart}", "import"),
            ("@typedef {{\n *   size: Size\n * }} Shape", "Size"),
            ("Takes {Cart}.", ""),
        ] {
            assert_eq!(names(comment, "a.js"), found, "{comment}");
        }
        assert_eq!(names("@param {Cart} cart", "a.ts"), "");
    }
}
