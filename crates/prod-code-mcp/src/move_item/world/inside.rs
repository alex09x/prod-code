/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The names that a module has from an `extern` block or from the call of a macro.

use super::scopes::{MACRO, Named, TYPE, VALUE, attributes, conditions, named};
use crate::move_item::needs::tokens;
use ra_ap_syntax::SyntaxKind::IDENT;
use ra_ap_syntax::{AstNode, SyntaxToken, ast};

/// The items of `extern "C" { fn open(); }`.
pub(super) fn foreign(block: &ast::ExternBlock) -> Vec<Named> {
    let around = attributes(block);
    let items = block.extern_item_list().into_iter();
    let items = items.flat_map(|it| it.extern_items());
    let items = items.filter_map(|it| named(&ast::Item::cast(it.syntax().clone())?));
    let items = items.map(|mut it| {
        it.attributes.extend(conditions(&around).cloned());
        it
    });
    items.collect()
}

/// `tokio::test` of `#[tokio::test(flavor = "..")]`.
pub(super) fn name_of(attribute: &str) -> &str {
    let inside = attribute.trim_start_matches(['#', '!', '[', ' ']);
    let end = inside.find(['(', ' ', ']', '=']).unwrap_or(inside.len());
    &inside[..end]
}

/// The macro that `#[proc_macro_derive(Take)] pub fn take(..)` is for other crates.
pub(super) fn derive(function: &Named) -> Option<Named> {
    let mut all = function.attributes.iter();
    let attribute = all.find(|it| name_of(it) == "proc_macro_derive")?;
    let inside = attribute.split_once('(')?.1;
    let end = inside.find([',', ')'])?;
    Some(Named {
        name: inside[..end].trim().to_string(),
        kinds: MACRO,
        ..function.clone()
    })
}

fn kinds_of(word: &str) -> Option<u8> {
    match word {
        "struct" => Some(TYPE | VALUE),
        "enum" | "union" | "type" | "trait" | "mod" => Some(TYPE),
        "fn" | "static" | "const" => Some(VALUE),
        _ => None,
    }
}

/// The path in `include!("tags.rs")`.
pub(super) fn included(call: &ast::MacroCall) -> Option<String> {
    let name = call.path()?.segment()?.name_ref()?;
    let text = call.token_tree()?.syntax().text().to_string();
    let inside = text.trim_matches(['(', ')', '[', ']', '{', '}', ' ', '\n']);
    let inside = inside.strip_prefix('"')?.strip_suffix('"')?;
    (name.text() == "include").then(|| inside.to_string())
}

/// The words in what a macro gets that it can make items of: `TEXT` in `tags! { TEXT = 1 }`. Those in
/// `serde::Serialize` and in attributes are names of others.
pub(super) fn words(call: &ast::MacroCall) -> Vec<String> {
    let all: Vec<SyntaxToken> = call
        .token_tree()
        .map_or(Vec::new(), |it| tokens(it.syntax()));
    let text = |at: Option<usize>| at.and_then(|it| all.get(it)).map_or("", |it| it.text());
    let is_sign = |one: Option<usize>| {
        let other = one.and_then(|it| it.checked_add(1));
        text(one) == ":" && text(other) == ":" || text(one) == "::"
    };
    let (mut words, mut end) = (Vec::new(), 0);
    for (at, word) in all.iter().enumerate() {
        if word.text() == "#" && text(Some(at + 1)) == "[" {
            let mut depth = 0;
            end = (at + 1..all.len())
                .find(|it| {
                    match text(Some(*it)) {
                        "[" => depth += 1,
                        "]" => depth -= 1,
                        _ => {}
                    }
                    depth == 0
                })
                .unwrap_or(all.len());
        }
        let is_path =
            is_sign(Some(at + 1)) || is_sign(at.checked_sub(2)) || text(at.checked_sub(1)) == "::";
        if word.kind() == IDENT && at >= end && !is_path {
            words.push(word.text().to_string());
        }
    }
    words
}

/// The names behind `enum` and other such words.
pub(super) fn declared(tokens: &[SyntaxToken]) -> Vec<(String, u8)> {
    let both = tokens.windows(2).filter(|it| it[1].kind() == IDENT);
    let found = both.filter_map(|it| Some((it[1].text().to_string(), kinds_of(it[0].text())?)));
    found.collect()
}

/// The items that the call of a macro seems to make, by the words in front of their names:
/// `bitflags! { pub struct Flags: u8 { .. } }`, `lazy_static! { static ref ALL: Vec<u8> = ..; }`.
pub(super) fn made(call: &ast::MacroCall) -> Vec<Named> {
    let Some(tree) = call.token_tree() else {
        return Vec::new();
    };
    let name = call.path().and_then(|it| it.segment()?.name_ref());
    let name = name.map_or(String::new(), |it| it.text().to_string());
    // `cfg_if! { if #[cfg(unix)] { fn open() {} } }` has them one step further in.
    let most = 1 + usize::from(name == "cfg_if");
    // Other macros can add a `pub` that is not written.
    let is_written = ["lazy_static", "thread_local", "bitflags"].contains(&name.as_str());
    let unsaid = (!is_written).then(|| "pub".to_string());
    let tokens = tree.syntax().descendants_with_tokens();
    let tokens = tokens.filter_map(|it| it.into_token());
    let tokens: Vec<SyntaxToken> = tokens.filter(|it| !it.kind().is_trivia()).collect();
    let text = |at: usize| tokens.get(at).map_or("", |it| it.text());
    let mut found = Vec::new();
    let mut visibility: Option<String> = None;
    let (mut depth, mut at) = (0, 0);
    while at < tokens.len() {
        let word = text(at);
        match word {
            "{" | "(" | "[" => depth += 1,
            "}" | ")" | "]" => depth -= 1,
            _ => {}
        }
        if matches!(word, "}" | ";") {
            visibility = None;
        }
        at += 1;
        if depth > most {
            continue;
        }
        if word == "pub" {
            let end = (at..tokens.len()).find(|it| text(*it) == ")");
            let end = end.filter(|_| text(at) == "(").map_or(at, |it| it + 1);
            visibility = Some((at - 1..end).map(text).collect());
            at = end;
            continue;
        }
        let Some(kinds) = kinds_of(word) else {
            continue;
        };
        let name = (at..).find(|it| !matches!(text(*it), "ref" | "mut"));
        let Some(name) = name.and_then(|it| tokens.get(it)) else {
            continue;
        };
        if name.kind() != IDENT {
            continue;
        }
        let is_constant = matches!(word, "static" | "const");
        found.push(Named {
            name: name.text().to_string(),
            kinds,
            attributes: Vec::new(),
            visibility: visibility.take().or(unsaid.clone()),
            span: name.text_range().into(),
            is_constant,
            is_module: word == "mod",
            krate: None,
            variants: Vec::new(),
            members: Vec::new(),
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use crate::move_item::world::scopes;
    use ra_ap_syntax::Edition;

    #[test]
    fn a_block_or_a_macro_can_have_names_in_it() {
        let told = |text: &str| -> Vec<String> {
            let scopes = scopes(text, &[], Edition::CURRENT);
            let items = scopes[0].items.iter().map(|it| {
                let visibility = it.visibility.as_deref().unwrap_or("-");
                format!("{visibility} {} {}", it.name, it.attributes.concat())
            });
            items.map(|it| it.trim_end().to_string()).collect()
        };
        for (text, names) in [
            (
                "#[cfg(unix)]\nextern \"C\" { fn open(); pub static ERR: u8; }",
                "- open #[cfg(unix)],pub ERR #[cfg(unix)]",
            ),
            (
                "bitflags! { #[derive(Clone)] pub struct Flags: u8 { const A = 1; } struct Own: u8 {} }",
                "pub Flags,- Own",
            ),
            (
                "lazy_static::lazy_static! { pub(crate) static ref ALL: Vec<u8> = make(); }",
                "pub(crate) ALL",
            ),
            (
                "thread_local!(static DEPTH: Cell<u8> = const { Cell::new(0) });",
                "- DEPTH",
            ),
            (
                "cfg_if! { if #[cfg(unix)] { mod unix; pub const fn open() { let x = 1; const Y: u8 = x; } } else { fn open() {} } }",
                "- unix #[cfg(unix)],pub open #[cfg(unix)],- open #[cfg(not(unix))]",
            ),
            ("impl_all!(u8, u16, String); println!(\"{}\", a);", ""),
        ] {
            assert_eq!(told(text).join(","), names, "{text}");
        }
    }
}
