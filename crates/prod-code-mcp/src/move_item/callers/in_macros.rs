/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The places that name an item in what macros get, and in the macros of a file.

use super::occurrences::{Path, Wanted};
use crate::move_item::needs::{
    Around, Role, TokenPath, imports, paths, tokens, without, without_braces,
};
use crate::move_item::rust_syntax::{range, unwrapped};
use crate::move_item::world::{MACRO, VALUE, scopes};
use ra_ap_syntax::ast::HasAttrs;
use ra_ap_syntax::{AstNode, Edition, SyntaxNode, SyntaxToken, T, ast};
use std::ops::Range;

/// Whether the star of the import at `at` can bring the item to somebody: the tokens of the macro have
/// its name or call it, or others get it by `pub use`.
fn is_star_used(list: &SyntaxNode, at: usize, wanted: &Wanted) -> bool {
    let all = tokens(list);
    let own = all.iter().position(|it| range_of(it).start == at);
    let before = own
        .and_then(|it| it.checked_sub(1))
        .map(|it| all[it].text());
    let is_it = |it: &str| it == wanted.name || wanted.functions.iter().any(|one| one == it);
    matches!(before, Some("pub" | ")")) || all.iter().any(|it| is_it(it.text()))
}

/// The number of modules in the tokens of a macro around a place: `mod $name { use super::*; }`.
pub(in crate::move_item) fn modules_around(list: &SyntaxNode, at: usize) -> usize {
    let trees = list.descendants().filter_map(ast::TokenTree::cast);
    let around = trees.filter(|it| range(it.syntax()).contains(&at));
    let is_module = |it: &ast::TokenTree| {
        let first = it.syntax().first_token();
        let before = first.and_then(|it| it.prev_token());
        let before = std::iter::successors(before, |it| it.prev_token());
        let mut words = before.filter(|it| !it.kind().is_trivia());
        let is_name = words.next().is_some_and(|it| it.kind() == T![ident]);
        let sign = words.next().map(|it| it.kind());
        let word = match sign {
            Some(T![$]) => words.next().map(|it| it.kind()),
            other => other,
        };
        is_name && word == Some(T![mod])
    };
    around.filter(is_module).count()
}

/// The paths of the import `statement`, which stands at `at` in the tokens `list` of a macro. One of a
/// module in there that goes by `super` is one of the module around the macro.
fn of_import(
    list: &SyntaxNode,
    (at, statement): (usize, &str),
    wanted: &Wanted,
    is_for_others: bool,
) -> Vec<Path> {
    let mut found = read_import(statement, at, wanted.name, is_for_others);
    found.retain(|(_, is_star)| !is_star || is_star_used(list, at, wanted));
    let depth = match found.iter().any(|(it, _)| it.parts[0] == "super") {
        true => modules_around(list, at),
        false => 0,
    };
    let all = found.into_iter().map(|(it, _)| it);
    let own = all.filter_map(|mut it| match it.parts[0] == "super" {
        true => out_of(&mut it.parts, &mut it.places, depth).then_some(it),
        false => Some(it),
    });
    own.collect()
}

/// Makes `super::super::a` a path of the module around `depth` others that the macro makes: that is
/// `self::super::a` for one. False for a path that stays in those.
fn out_of(parts: &mut Vec<String>, places: &mut Vec<usize>, depth: usize) -> bool {
    let supers = parts.iter().take_while(|it| *it == "super").count();
    if supers < depth {
        return false;
    }
    if depth > 0 {
        parts.splice(..depth, ["self".to_string()]);
        places.drain(1..depth);
    }
    true
}

/// The same as the import says it, each with whether it is a star.
fn read_import(statement: &str, at: usize, name: &str, is_for_others: bool) -> Vec<(Path, bool)> {
    // The syntax of an import has no `$`.
    let is_of_macro = statement.contains('$');
    let plain = statement.replace('$', " ");
    let read = scopes(&plain, &[], Edition::CURRENT).into_iter();
    let uses = read.flat_map(|it| it.uses).map(|one| {
        let mut parts = one.parts;
        let own = plain[one.leaf.clone()].split(" as ").next().unwrap_or("");
        let mut starts = own.split("::").scan(0, |next, part| {
            let start = *next + part.len() - part.trim_start().len();
            *next += part.len() + 2;
            Some(at + one.leaf.start + start)
        });
        let mut own: Vec<usize> = starts.by_ref().collect();
        if one.local.is_none() {
            parts.push(name.to_string());
        }
        // Those in front of a group have the place of the leaf.
        own.drain(..own.len().saturating_sub(parts.len()));
        let mut places = vec![at + one.leaf.start; parts.len() - own.len()];
        places.append(&mut own);
        let path = Path {
            places,
            parts,
            is_global: one.is_global,
            kinds: u8::MAX,
            last: u8::MAX,
            role: Role::Import,
            imported: 0,
            is_inside: false,
            around: Around::default(),
            is_fixed: is_of_macro || one.local.is_none(),
            by_caller: None,
            is_for_others,
            is_in_rules: false,
            is_by_crate: false,
            statement: (!is_of_macro).then_some(at),
        };
        (path, one.local.is_none())
    });
    uses.collect()
}

/// What the last name of a path can be, by the token behind it.
fn last_at(words: &[SyntaxToken], behind: usize) -> u8 {
    match words.get(behind).map(|it| it.kind()) {
        Some(T![!]) => MACRO,
        Some(T!['(']) => VALUE,
        _ => u8::MAX,
    }
}

/// The imports in what macros such as `cfg_if!` get, and the paths from `$crate` on in the macros that
/// the file declares.
pub(super) fn in_macros(tree: &SyntaxNode, wanted: &Wanted) -> Vec<Path> {
    let (name, mut found) = (wanted.name, Vec::new());
    for call in tree.descendants().filter_map(ast::MacroCall::cast) {
        let Some(list) = call.token_tree() else {
            continue;
        };
        for (at, statement) in imports(list.syntax()) {
            found.extend(of_import(list.syntax(), (at, &statement), wanted, false));
        }
    }
    for own in tree.descendants().filter_map(ast::MacroRules::cast) {
        let mut attributes = own.attrs().map(|it| it.syntax().text().to_string());
        let is_exported = attributes.any(|it| it.contains("macro_export"));
        let Some(list) = own.token_tree() else {
            continue;
        };
        // The path alone tells too little of `use $crate::a::{one, take};`.
        let mut groups = imports(list.syntax());
        groups.retain(|(_, it)| it.contains("$crate") && it.contains(['{', '*']));
        for (at, statement) in &groups {
            let own = (*at, statement.as_str());
            found.extend(of_import(list.syntax(), own, wanted, is_exported));
        }
        // `use shop::Roots;` means the same wherever the macro is called.
        let others = imports(list.syntax()).into_iter();
        let others: Vec<_> = others.filter(|(_, it)| !it.contains('$')).collect();
        for (at, statement) in &others {
            let own = (*at, statement.as_str());
            found.extend(of_import(list.syntax(), own, wanted, false));
        }
        let is_grouped = |at: usize| {
            let all = groups.iter().chain(&others);
            let mut spans = all.map(|(start, it)| *start..start + it.len());
            spans.any(|it| it.contains(&at))
        };
        let words = tokens(list.syntax());
        // `five!()`, which is a macro of this name in the place of the call.
        let is_call = |it: &TokenPath| {
            let is_alone = it.parts.len() == 1 && !it.is_global && !it.is_of_macro;
            is_alone && it.parts[0] == name && words.get(it.end).is_some_and(|it| it.text() == "!")
        };
        let is_path = |it: &TokenPath| it.is_of_macro || it.parts.len() > 1;
        let all = paths(&words).into_iter();
        let all = all.filter(|it| (is_path(it) && !is_grouped(it.places[0])) || is_call(it));
        let end = range(own.syntax()).end;
        found.extend(all.filter_map(|mut it| {
            let is_in_rules = is_call(&it);
            let is_near = matches!(it.parts[0].as_str(), "self" | "super");
            let depth = match is_near {
                true => modules_around(list.syntax(), it.places[0]),
                false => 0,
            };
            if !out_of(&mut it.parts, &mut it.places, depth) {
                return None;
            }
            let last = last_at(&words, it.end);
            Some(Path {
                by_caller: is_near.then_some(end),
                is_for_others: is_exported && it.is_of_macro,
                parts: it.parts,
                places: it.places,
                is_global: it.is_global,
                kinds: if is_in_rules { MACRO } else { u8::MAX },
                last,
                role: Role::Tokens,
                imported: 0,
                is_inside: false,
                around: Around::default(),
                is_fixed: false,
                is_in_rules,
                is_by_crate: false,
                statement: None,
            })
        }));
        found.extend(by_crate(&list, &words, is_exported));
    }
    found
}

/// `use $crate::a;` in a macro.
struct Brought {
    /// The name that it brings, and its path.
    local: String,
    parts: Vec<String>,
    /// Its place, the statement, and the braces around it.
    leaf: usize,
    span: Range<usize>,
    within: Range<usize>,
}

/// The imports from `$crate` on that the body of a macro has.
fn brought(list: &ast::TokenTree) -> Vec<Brought> {
    let mut found = Vec::new();
    for (at, statement) in imports(list.syntax()) {
        if !statement.contains("$crate") {
            continue;
        }
        let trees = list.syntax().descendants().filter_map(ast::TokenTree::cast);
        let around = trees.map(|it| range(it.syntax()));
        let around = around.filter(|it| it.contains(&at));
        let within = around.min_by_key(|it| it.len()).unwrap_or(at..at);
        let read = scopes(&statement.replace('$', " "), &[], Edition::CURRENT);
        for one in read.into_iter().flat_map(|it| it.uses) {
            found.extend(one.local.map(|local| Brought {
                local,
                parts: one.parts,
                leaf: at + one.leaf.start,
                span: at..at + statement.len(),
                within: within.clone(),
            }));
        }
    }
    found
}

/// The paths of a macro that go by its own import: `a::take` behind `use $crate::a;`.
fn by_crate(list: &ast::TokenTree, words: &[SyntaxToken], is_exported: bool) -> Vec<Path> {
    let all = brought(list);
    let own = paths(words).into_iter().filter(|it| {
        let is_import = all.iter().any(|one| one.span.contains(&it.places[0]));
        !(is_import || it.is_global || it.is_of_macro) && it.parts.len() > 1
    });
    let own = own.filter_map(|it| {
        let by = all.iter().find(|one| {
            let is_near = one.within.contains(&it.places[0]);
            is_near && one.local == it.parts[0]
        })?;
        let count = by.parts.len();
        let start = vec![it.places[0]; count];
        Some(Path {
            by_caller: None,
            parts: [by.parts.as_slice(), &it.parts[1..]].concat(),
            places: [start.as_slice(), &it.places[1..]].concat(),
            is_global: false,
            kinds: u8::MAX,
            last: last_at(words, it.end),
            role: Role::Tokens,
            imported: count,
            is_inside: false,
            around: Around::default(),
            is_fixed: false,
            is_for_others: is_exported,
            is_in_rules: false,
            is_by_crate: true,
            statement: None,
        })
    });
    own.collect()
}

/// `text` without the imports of its macros that nothing goes by any more. In the text `before`
/// something did. An import of a trait never has a word that goes by it.
pub(super) fn without_spare(text: &str, before: &str, edition: Edition) -> String {
    // The number of the macro and the name that the import brings, and where it and its statement are.
    type Spare = ((usize, String), usize, Range<usize>);
    let spare = |text: &str| -> Vec<Spare> {
        let tree = unwrapped(text, edition).tree;
        let own = tree
            .syntax()
            .descendants()
            .filter_map(ast::MacroRules::cast);
        let lists = own.filter_map(|it| it.token_tree());
        let found = lists.enumerate().flat_map(|(number, list)| {
            let words = tokens(list.syntax());
            let is_used = |one: &Brought| {
                let mut words = words.iter().map(|it| (it.text(), range_of(it).start));
                words.any(|(it, at)| {
                    it == one.local && one.within.contains(&at) && !one.span.contains(&at)
                })
            };
            let spare = brought(&list).into_iter().filter(|it| !is_used(it));
            let spare = spare.map(|it| ((number, it.local), it.leaf, it.span));
            spare.collect::<Vec<_>>()
        });
        found.collect()
    };
    let known = spare(before);
    let mut out = text.to_string();
    let mut gone = spare(text);
    gone.retain(|(one, ..)| !known.iter().any(|(it, ..)| it == one));
    for (_, leaf, span) in gone.into_iter().rev() {
        // The syntax of an import has no `$`.
        let statement = text[span.clone()].replace('$', " ");
        let Some((rest, _)) = without(&statement, leaf - span.start, edition) else {
            continue;
        };
        let rest = without_braces(&rest, "", edition).replace(" crate::", "$crate::");
        let below = &text[span.end..];
        let blank = match rest.trim().is_empty() {
            true => below.len() - below.trim_start().len(),
            false => 0,
        };
        out.replace_range(span.start..span.end + blank, rest.trim_end());
    }
    out
}

fn range_of(token: &SyntaxToken) -> Range<usize> {
    let span = token.text_range();
    span.start().into()..span.end().into()
}
