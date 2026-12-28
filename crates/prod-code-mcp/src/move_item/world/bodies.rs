/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a macro of `macro_rules!` has in its body.

use super::inside::declared;
use super::{File, Leaf, Target, is_condition, leaves};
use crate::move_item::needs::{Names, conditional, imports, names_in_rules, tokens};
use crate::move_item::rust_syntax::{parse, range, unwrapped};
use ra_ap_syntax::{AstNode, Edition, SyntaxToken, ast};
use std::collections::BTreeMap;

/// What a macro of `macro_rules!` writes.
pub(in crate::move_item) struct Body {
    pub names: Names,
    /// Its imports for the module that calls it, and whether `$crate` stands in front.
    pub uses: Vec<(Leaf, bool)>,
    /// The names of the items that it always makes.
    pub items: Vec<(String, u8)>,
    /// The conditions of all places where it writes what it gets. `None` when they differ.
    pub given: Option<Vec<String>>,
    /// It writes nothing of that: `macro_rules! debug { ($($it:tt)*) => {} }`.
    pub is_empty: bool,
    /// It hands on each item as it gets it, or nothing at all.
    pub is_whole: bool,
    /// The attributes that it writes in front of what it gets, besides those.
    pub dress: Vec<String>,
}

/// The attributes in front of the token `at`, as the text has them.
fn attributes_before(all: &[SyntaxToken], at: usize, text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut end = at;
    while let Some(close) = end.checked_sub(1).filter(|it| all[*it].text() == "]") {
        let mut depth = 0;
        let open = (0..=close).rev().find(|it| {
            match all[*it].text() {
                "]" => depth += 1,
                "[" => depth -= 1,
                _ => {}
            }
            depth == 0
        });
        let sign = open.and_then(|it| it.checked_sub(1));
        let Some(sign) = sign.filter(|it| all[*it].text() == "#") else {
            break;
        };
        let start = usize::from(all[sign].text_range().start());
        found.push(text[start..all[close].text_range().end().into()].to_string());
        end = sign;
    }
    found.reverse();
    found
}

/// Whether the rule `($($it:item)*) => { $( #[cfg(unix)] $it )* }` hands on each item as it is: once,
/// and with nothing besides but attributes in front.
fn hands_on(asked: &ast::TokenTree, written: &ast::TokenTree) -> bool {
    let inside = |tree: &ast::TokenTree| -> Vec<String> {
        let all = tokens(tree.syntax()).into_iter().skip(1);
        let mut all: Vec<String> = all.map(|it| it.text().to_string()).collect();
        all.pop();
        all
    };
    let (asked, mut written) = (inside(asked), inside(written));
    if written.is_empty() {
        return true;
    }
    while let Some(start) = written.iter().position(|it| it == "#") {
        let mut depth = 0;
        let end = written[start..].iter().position(|it| {
            match it.as_str() {
                "[" => depth += 1,
                "]" => depth -= 1,
                _ => {}
            }
            it == "]" && depth == 0
        });
        let Some(end) = end.map(|it| start + it) else {
            return false;
        };
        let is_plain = !written[start..end].iter().any(|it| it == "$");
        if !is_plain || written.get(end + 1).is_none_or(|it| it != "#" && it != "$") {
            return false;
        }
        written.drain(start..=end);
        // `#[cfg(unix)] $( $it )*` is for the first one only.
        if written.get(start + 1).is_some_and(|it| it == "(") {
            return false;
        }
    }
    // `$( $it )*`, or `$it` for a macro that gets a single one
    let one = |all: &[String]| -> Option<(Vec<String>, bool)> {
        let is_repeated = all.get(1).is_some_and(|it| it == "(");
        let end = all.iter().rposition(|it| it == ")");
        let own = match end.filter(|_| is_repeated) {
            Some(end) if all[0] == "$" && all.len() <= end + 3 => &all[2..end],
            Some(_) => return None,
            None => all,
        };
        (own.first()? == "$").then(|| (own[1..].to_vec(), is_repeated))
    };
    let Some((gets, writes)) = one(&asked).zip(one(&written)) else {
        return false;
    };
    let ([name, sign, kind], [own]) = (gets.0.as_slice(), writes.0.as_slice()) else {
        return false;
    };
    let is_item = kind == "item" || (kind == "tt" && gets.1);
    sign == ":" && is_item && name == own && gets.1 == writes.1
}

impl Body {
    pub fn new(rules: &ast::MacroRules) -> Self {
        let whole = rules.token_tree().into_iter();
        let parts = whole.flat_map(|it| it.syntax().children().collect::<Vec<_>>());
        let parts: Vec<_> = parts.filter_map(ast::TokenTree::cast).collect();
        let written: Vec<_> = parts.iter().skip(1).step_by(2).collect();
        let is_whole = parts
            .chunks(2)
            .all(|it| it.len() == 2 && hands_on(&it[0], &it[1]));
        // `$( use a::*; )*` is no block, and `mod tests { use super::*; }` has its own names.
        let is_near = |all: &ast::TokenTree, at: usize| {
            let mut inner = all.syntax().descendants().skip(1);
            !inner.any(|it| {
                let before = it.prev_sibling_or_token();
                let is_repeated = before.is_some_and(|it| it.to_string() == "$");
                range(&it).contains(&at) && !is_repeated
            })
        };
        let uses = written.iter().flat_map(|it| {
            let own = imports(it.syntax()).into_iter();
            let own = own.filter(|(at, _)| is_near(it, *at));
            own.flat_map(|(_, statement)| read(&statement))
        });
        let items = written.iter().flat_map(|it| declared(&tokens(it.syntax())));
        let variables = |all: &[SyntaxToken]| -> Vec<usize> {
            let is_variable = |at: &usize| {
                let name = all.get(at + 1).map_or("", |it| it.text());
                all[*at].text() == "$" && name != "crate" && name.starts_with(char::is_alphabetic)
            };
            (0..all.len()).filter(is_variable).collect()
        };
        let mut each = written.iter().map(|it| variables(&tokens(it.syntax())));
        let is_empty = each.all(|it| it.is_empty());
        let given = written.iter().map(|it| {
            let all = tokens(it.syntax());
            let conditional = conditional(&all);
            let places = variables(&all).into_iter();
            let each = places.map(|at| {
                let own = conditional.iter().filter(|(span, _)| span.contains(&at));
                own.flat_map(|(_, it)| it.clone()).collect::<Vec<_>>()
            });
            let each: Vec<Vec<String>> = each.collect();
            let first = each.first().cloned().unwrap_or_default();
            let is_one = each.iter().all(|it| *it == first);
            (is_one && !(first.is_empty() && !conditional.is_empty())).then_some(first)
        });
        let given: Vec<Option<Vec<String>>> = given.collect();
        let is_one = given.windows(2).all(|it| it[0] == it[1]);
        let is_same = is_one && !rules.syntax().text().to_string().contains("cfg!");
        let given = given.into_iter().next().flatten().filter(|_| is_same);
        let start = usize::from(rules.syntax().text_range().start());
        let text = format!("{}{}", " ".repeat(start), rules.syntax().text());
        let dress = written.first().map_or(Vec::new(), |it| {
            let all = tokens(it.syntax());
            let first = variables(&all).into_iter().next();
            first.map_or(Vec::new(), |at| attributes_before(&all, at, &text))
        });
        let dress = dress.into_iter().filter(|it| !is_condition(it));
        Self {
            dress: dress.collect(),
            given,
            is_empty,
            is_whole,
            names: names_in_rules(rules),
            uses: uses.collect(),
            items: items.collect(),
        }
    }
}

/// The parts of `use $crate::a::{one, two};`.
fn read(statement: &str) -> Vec<(Leaf, bool)> {
    let plain = statement.replace("$crate", "crate");
    let is_of_macro = plain != statement;
    if plain.contains('$') {
        return Vec::new();
    }
    let tree = parse(&plain, Edition::CURRENT);
    let mut uses = tree.syntax().children().filter_map(ast::Use::cast);
    let tree = uses.next().and_then(|it| it.use_tree());
    let all = tree.map_or(Vec::new(), |it| leaves(&it));
    all.into_iter().map(|it| (it, is_of_macro)).collect()
}

impl File {
    /// The macros of the file by the ends of their items.
    pub(super) fn bodies(&self) -> &BTreeMap<usize, Body> {
        self.bodies.get_or_init(|| {
            if !self.text.contains("macro_rules!") {
                return BTreeMap::new();
            }
            let tree = unwrapped(&self.text, self.edition).tree;
            let all = tree
                .syntax()
                .descendants()
                .filter_map(ast::MacroRules::cast);
            all.map(|it| (range(it.syntax()).end, Body::new(&it)))
                .collect()
        })
    }
}

impl Target {
    /// What a macro of the checkout has in its body.
    pub(super) fn body(&self) -> Option<&Body> {
        let Target::Item(home, index) = self else {
            return None;
        };
        home.file.bodies().get(&home.scope().items[*index].span.end)
    }
}
