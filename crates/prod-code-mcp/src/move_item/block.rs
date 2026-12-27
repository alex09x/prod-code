/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The `impl` that a method goes to in another module.

use super::item::with_item;
use super::needs::names;
use super::rust_syntax::{behind_comments, item_at, line_start, range, start_of, unwrapped};
use super::world::{Place, World, attributes};
use ra_ap_syntax::{AstNode, Edition, SyntaxElement, SyntaxKind, SyntaxToken, ast};
use std::collections::BTreeSet;
use std::ops::Range;

/// The `impl` for a method in its new module.
#[derive(Clone, Debug)]
pub(super) enum Block {
    /// One that is there, by its number among those of the file.
    Known(usize),
    /// The lines of a new one down to its brace.
    New(String),
}

/// The `impl` that a method leaves.
pub(super) struct Old {
    /// The name of its type.
    pub owner: String,
    /// The places of its word and of its braces.
    pub places: (usize, usize, usize),
    pub is_of_trait: bool,
}

impl Old {
    /// The one around the item `name` at this line of `text`.
    pub fn around(text: &str, line: u32, name: &str, edition: Edition) -> Option<Self> {
        let item = item_at(text, line, Some(name), edition)?;
        let list = ast::AssocItemList::cast(item.parent()?)?;
        let of = ast::Impl::cast(list.syntax().parent()?)?;
        let start = |it: SyntaxToken| usize::from(it.text_range().start());
        let owner = match of.self_ty()? {
            ast::Type::PathType(it) => it.path()?.segment()?.name_ref()?.text().to_string(),
            other => other.syntax().text().to_string(),
        };
        Some(Self {
            owner,
            places: (
                start(of.impl_token()?),
                start(list.l_curly_token()?),
                start(list.r_curly_token()?),
            ),
            is_of_trait: of.trait_().is_some(),
        })
    }
}

/// The lines of the `impl` from its attributes down to its brace, with these `conditions` as well. Its
/// documentation and the comments above it go with the last item alone.
pub(super) fn head(text: &str, of: &ast::Impl, conditions: &[String]) -> Option<Head> {
    let list = of.assoc_item_list()?;
    let own = usize::from(first(of)?.text_range().start());
    let start = match is_last(of) {
        true => start_of(text, of.syntax()),
        false => own,
    };
    let line = line_start(text, own);
    let indent = &text[line..own];
    let lines = conditions.iter().map(|it| format!("{it}\n{indent}"));
    let end = list.l_curly_token()?.text_range().end();
    Some(Head {
        span: line_start(text, start)..end.into(),
        more: (own, lines.collect()),
    })
}

/// Where the head of an `impl` is in the text of its file.
pub(super) struct Head {
    pub span: Range<usize>,
    /// What to write in it, and where.
    pub more: (usize, String),
}

/// The first part of the `impl` behind its documentation.
fn first(of: &ast::Impl) -> Option<SyntaxElement> {
    let mut parts = of.syntax().children_with_tokens();
    parts.find(|it| {
        let is_text = ["///", "/**"]
            .iter()
            .any(|sign| it.to_string().starts_with(sign));
        !it.kind().is_trivia() && !is_text
    })
}

/// Whether the `impl` has nothing but the item that moves.
fn is_last(of: &ast::Impl) -> bool {
    let list = of.assoc_item_list();
    list.is_some_and(|it| it.assoc_items().count() < 2)
}

/// The `impl` of the module `new` that is for the same values and builds as `of` in `old`. There is none
/// for one that goes as a whole and has a remark.
pub(super) fn known(world: &World, (old, new): (&Place, &Place), of: &ast::Impl) -> Option<usize> {
    let start = start_of(&old.file.text, of.syntax());
    let has_remark = first(of).is_some_and(|it| usize::from(it.text_range().start()) > start);
    if is_last(of) && has_remark {
        return None;
    }
    let wanted = meaning(world, old, of);
    let tree = unwrapped(&new.file.text, new.file.edition).tree;
    let all = tree.syntax().descendants().filter_map(ast::Impl::cast);
    let mut own = all.enumerate().filter(|(_, it)| {
        let around = it.syntax().parent().map(|it| it.kind());
        it.trait_().is_none() && around.is_some_and(ast::SourceFile::can_cast)
    });
    own.find(|(_, it)| meaning(world, new, it) == wanted)
        .map(|(number, _)| number)
}

/// The conditions and the other attributes of the `impl`, and its head with what the names in it lead
/// to.
fn meaning(world: &World, place: &Place, of: &ast::Impl) -> (BTreeSet<String>, String) {
    let at = behind_comments(of.syntax());
    let around = unwrapped(&place.file.text, place.file.edition).conditions_at(at);
    let around = around.into_iter().chain(world.conditions_of(place));
    let own = attributes(of).into_iter().chain(around).collect();
    let used = names(of.syntax(), &|_| false).used;
    let list = of.assoc_item_list().map(|it| range(it.syntax()));
    let is_head = |at: usize| list.as_ref().is_none_or(|it| at < it.start);
    let (mut told, mut done) = (Vec::new(), 0);
    let tokens = of.syntax().descendants_with_tokens();
    for token in tokens.filter_map(|it| it.into_token()) {
        let at = usize::from(token.text_range().start());
        let is_attribute = token.kind() == SyntaxKind::OUTER_DOC_COMMENT
            || token
                .parent_ancestors()
                .any(|it| ast::Attr::can_cast(it.kind()));
        if token.kind().is_trivia() || is_attribute || !is_head(at) || at < done {
            continue;
        }
        let Some(one) = used.iter().find(|it| it.places[0] == at) else {
            told.push(token.text().to_string());
            continue;
        };
        let found = world.follow_in_code(place, &one.parts, one.is_global, u8::MAX);
        let keys: BTreeSet<String> = found.iter().map(|it| it.target.key()).collect();
        let keys: Vec<String> = keys.into_iter().collect();
        match keys.is_empty() {
            true => told.push(token.text().to_string()),
            false => {
                told.push(keys.join(" or "));
                let last = one.places.iter().zip(&one.parts).next_back();
                done = last.map_or(0, |(at, it)| at + it.len());
            }
        }
    }
    // `where T: Shown,`
    if told.last().is_some_and(|it| it == ",") {
        told.pop();
    }
    (own, told.join(" "))
}

/// `text` with the method `item` at the end of its block. `from` is the file that it comes from.
pub(super) fn with_method(
    text: &str,
    block: &Block,
    (item, from): (&str, &str),
    edition: Edition,
) -> String {
    let number = match block {
        Block::Known(number) => *number,
        Block::New(head) => {
            let indent = &head[..head.len() - head.trim_start_matches([' ', '\t']).len()];
            let whole = format!("{head}\n{}\n{indent}}}", item.trim_end());
            let whole = super::inline::outdented(&whole, indent, edition);
            return with_item(text, &whole, from, edition);
        }
    };
    let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let item = item.replace("\r\n", "\n").replace('\n', ending);
    let tree = unwrapped(text, edition).tree;
    let mut all = tree.syntax().descendants().filter_map(ast::Impl::cast);
    let brace = all.nth(number).and_then(|it| it.assoc_item_list());
    let brace = brace.and_then(|it| it.r_curly_token());
    let close = brace.map_or(text.len(), |it| usize::from(it.text_range().start()));
    let before = text[..close].trim_end_matches([' ', '\t']);
    let gap = match before.trim_end().ends_with('{') {
        true if before.ends_with('\n') => "",
        _ => ending,
    };
    format!("{before}{gap}{}{ending}{}", item.trim_end(), &text[close..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_method_goes_to_the_end_of_its_block() {
        let item = "    pub(crate) fn two(&self) {}";
        for (text, wanted) in [
            (
                "impl Shop {\n    fn one(&self) {}\n}\nimpl Other {}\n",
                "impl Shop {\n    fn one(&self) {}\n\n    pub(crate) fn two(&self) {}\n}\nimpl Other {}\n",
            ),
            (
                "impl Shop {\r\n}\r\n",
                "impl Shop {\r\n    pub(crate) fn two(&self) {}\r\n}\r\n",
            ),
            (
                "impl Shop {}\n",
                "impl Shop {\n    pub(crate) fn two(&self) {}\n}\n",
            ),
        ] {
            let block = Block::Known(0);
            let with = with_method(text, &block, (item, text), Edition::CURRENT);
            assert_eq!(with, wanted);
        }
        let block = Block::New("impl<T> Shop<T>\nwhere\n    T: Shown,\n{".to_string());
        let with = with_method("", &block, (item, "\r\n"), Edition::CURRENT);
        assert_eq!(
            with.replace("\r\n", "\n"),
            "impl<T> Shop<T>\nwhere\n    T: Shown,\n{\n    pub(crate) fn two(&self) {}\n}\n"
        );
        assert_eq!(with.matches("\r\n").count(), 6);
    }
}
