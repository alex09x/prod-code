/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a plain name means for a move out of a Rust file.

use super::types::SymbolHit;
use crate::move_item::rust_syntax::unwrapped;
use ra_ap_syntax::{AstNode, Edition, SourceFile, SyntaxNode, ast};
use std::path::Path;

/// How far a declaration is from an item at the top of its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Top,
    /// It is in this many inline modules.
    Inside(usize),
    /// A method, a local, or a `mod x;` line, which moves with its file.
    Other,
}

fn kind(hit: &SymbolHit) -> Option<Kind> {
    let text = std::fs::read_to_string(&hit.path).ok()?;
    let at = crate::signature::offset_of(&text, hit.line, hit.col)?;
    let file = unwrapped(&text, Edition::CURRENT).tree;
    let name = file.syntax().token_at_offset((at as u32).into());
    let mut around = name.right_biased()?.parent_ancestors();
    let own =
        around.find(|it| ast::Item::can_cast(it.kind()) || ast::AssocItem::can_cast(it.kind()))?;
    // A field or a parameter is in an item, and is none.
    let mut names = own.children().filter_map(ast::Name::cast);
    if !names.any(|it| it.syntax().text_range().contains((at as u32).into())) {
        return Some(Kind::Other);
    }
    let is_line = ast::Module::cast(own.clone()).is_some_and(|it| it.item_list().is_none());
    let mut modules = 0;
    for above in own.ancestors().skip(1) {
        if ast::ItemList::can_cast(above.kind()) {
            modules += 1;
        } else if !(ast::Module::can_cast(above.kind()) || SourceFile::can_cast(above.kind())) {
            return Some(Kind::Other);
        }
    }
    Some(match modules {
        _ if is_line => Kind::Other,
        0 => Kind::Top,
        modules => Kind::Inside(modules),
    })
}

/// The one of `hits` that a move takes when its name says no more: the item, and none of the methods,
/// tests and `mod` lines that are called like it. `None` when there are several.
pub(super) fn item(hits: &[SymbolHit]) -> Option<SymbolHit> {
    let is_rust = |it: &SymbolHit| it.path.extension().is_some_and(|it| it == "rs");
    if !hits.iter().all(is_rust) {
        return None;
    }
    let kinds: Vec<Kind> = hits.iter().map(kind).collect::<Option<_>>()?;
    let best = *kinds.iter().min()?;
    let mut found = hits.iter().zip(&kinds).filter(|(_, it)| **it == best);
    match (found.next(), found.next()) {
        (Some((hit, _)), None) if best != Kind::Other => Some(hit.clone()),
        _ => None,
    }
}

/// What a declaration is called in a list of them.
fn label(item: &SyntaxNode) -> &'static str {
    match ast::Item::cast(item.clone()) {
        Some(ast::Item::Struct(_)) => "Struct",
        Some(ast::Item::Enum(_)) => "Enum",
        Some(ast::Item::Union(_)) => "Union",
        Some(ast::Item::Trait(_)) => "Interface",
        Some(ast::Item::TypeAlias(_)) => "TypeParameter",
        Some(ast::Item::Const(_) | ast::Item::Static(_)) => "Constant",
        Some(ast::Item::Module(_)) => "Module",
        Some(ast::Item::MacroRules(_) | ast::Item::MacroDef(_)) => "Macro",
        _ => "Function",
    }
}

/// The type that the `impl` around a function or a constant is for.
fn owner(member: &SyntaxNode) -> Option<String> {
    let around = member.ancestors().find_map(ast::Impl::cast)?;
    let ast::Type::PathType(of) = around.self_ty()? else {
        return None;
    };
    Some(of.path()?.segment()?.name_ref()?.text().to_string())
}

/// The item `take` or the method `Shop::take` that the file declares, when it is the only one. The
/// index can be behind the file, and a search takes `map` for `Map`.
pub(super) fn named(file: &Path, symbol: &str) -> Option<SymbolHit> {
    let text = std::fs::read_to_string(file).ok()?;
    let parts: Vec<&str> = symbol.split("::").collect();
    let (of, name) = match parts.as_slice() {
        [name] => (None, *name),
        [of, name] => (Some(*of), *name),
        _ => return None,
    };
    let tree = unwrapped(&text, Edition::CURRENT).tree;
    let names = tree.syntax().descendants().filter_map(ast::Name::cast);
    let plain = |it: &str| it.trim_start_matches("r#").to_string();
    let same = names.filter(|it| plain(&it.syntax().text().to_string()) == name);
    let hits = same.filter_map(|it| {
        let own = it.syntax().parent()?;
        let is_member = own
            .parent()
            .is_some_and(|it| ast::AssocItemList::can_cast(it.kind()));
        let is_it = match of {
            Some(of) => is_member && owner(&own).as_deref() == Some(of),
            None => !is_member && ast::Item::can_cast(own.kind()),
        };
        let at = usize::from(it.syntax().text_range().start());
        let (line, col) = crate::signature::position_at(&text, at).ok()?;
        is_it.then(|| SymbolHit {
            path: file.to_path_buf(),
            name: name.to_string(),
            kind: label(&own),
            container: of.map(String::from),
            line,
            col,
        })
    });
    let hits: Vec<SymbolHit> = hits.collect();
    match (of, hits.as_slice()) {
        (Some(_), [one]) => Some(one.clone()),
        (Some(_), _) | (None, []) => None,
        (None, _) => item(&hits),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prod_code_testkit::Workspace;

    #[test]
    fn the_file_tells_where_its_items_are() {
        let text = "pub trait Parser {\n    fn map(self);\n}\npub struct Map;\nimpl Parser for Map {\n    \
                    fn map(self) {}\n}\nimpl<T> Port<T> {\n    fn map() {}\n    fn open() {}\n}\n\
                    cfg_net! {\n    pub fn net() {}\n}\nmod tests {\n    fn r#type() {}\n    fn map() {}\n}\n\
                    #[cfg(unix)]\nfn two() {}\n#[cfg(windows)]\nfn two() {}\n";
        let ws = Workspace::new(&[("a.rs", text)]);
        let place = |symbol: &str| {
            let hit = named(&ws.path("a.rs"), symbol);
            hit.map(|it| (it.line, it.col))
        };
        assert_eq!(place("Map"), Some((4, 12)));
        assert_eq!(place("Port::map"), Some((9, 8)));
        assert_eq!(place("Map::map"), Some((6, 8)));
        assert_eq!(place("net"), Some((13, 12)));
        assert_eq!(place("type"), Some((16, 8)));
        assert_eq!(place("map"), Some((17, 8)));
        for unknown in ["two", "open", "MAP", "Other::map", "a::Port::map"] {
            assert_eq!(place(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn a_plain_name_is_that_of_the_item() {
        let text = "pub struct Port { parse: u8 }\nimpl Port {\n    fn parse() {}\n}\nfn parse() {}\nmod disk;\nfn disk() {}\nmod tests {\n    fn parse() {}\n}\n#[cfg(unix)]\nfn two() {}\n#[cfg(not(unix))]\nfn two() {}\n";
        let ws = Workspace::new(&[("a.rs", text), ("b.rs", "fn parse() {}\n")]);
        let hit = |file: &str, line: u32, col: u32| SymbolHit {
            path: ws.path(file),
            name: "parse".to_string(),
            kind: "Function",
            container: None,
            line,
            col,
        };
        let line = |hits: &[SymbolHit]| item(hits).map(|it| it.line);
        let (method, function, test) = (hit("a.rs", 3, 8), hit("a.rs", 5, 4), hit("a.rs", 9, 8));
        assert_eq!(
            line(&[method.clone(), function.clone(), test.clone()]),
            Some(5)
        );
        assert_eq!(line(&[method.clone(), test]), Some(9));
        assert_eq!(line(&[method.clone(), method]), None);
        assert_eq!(line(&[hit("a.rs", 1, 19), function.clone()]), Some(5));
        assert_eq!(line(&[hit("a.rs", 6, 5), hit("a.rs", 7, 4)]), Some(7));
        assert_eq!(line(&[hit("a.rs", 12, 4), hit("a.rs", 14, 4)]), None);
        assert_eq!(line(&[function, hit("b.rs", 1, 4)]), None);
    }
}
