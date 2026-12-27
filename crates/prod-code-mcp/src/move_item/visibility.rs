/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A private item moved into a sibling module is still private there, so the module it came
//! from, which still names it, can no longer reach it (E0432, E0425). It becomes `pub(crate)`,
//! the narrowest visibility that reaches a sibling (#1933, #1893).

use ra_ap_syntax::{AstNode, Edition, NodeOrToken, SyntaxKind, SyntaxNode, SyntaxToken, ast};

use super::rust_syntax::{parse, range};

/// `item` with `pub(crate) ` in front of its first keyword (after attributes and doc comments),
/// or `None` when it has a visibility already or takes none (`impl`, `macro_rules!`).
pub(crate) fn with_crate_visibility(item: &str, edition: Edition) -> Option<String> {
    with_visibility(item, "pub(crate)", edition)
}

pub(super) fn with_visibility(item: &str, visibility: &str, edition: Edition) -> Option<String> {
    let file = parse(item, edition);
    let node = file
        .syntax()
        .children()
        .find(|n| ast::Item::can_cast(n.kind()))?;
    if ast::Impl::can_cast(node.kind()) || ast::MacroRules::can_cast(node.kind()) {
        return None;
    }
    if node.children().find_map(ast::Visibility::cast).is_some() {
        return None;
    }
    // Attributes, blanks and comments come before the first keyword.
    let mut parts = node.children_with_tokens();
    let first = parts.find(|it| it.kind() != SyntaxKind::ATTR && !is_comment(it))?;
    let at = usize::from(first.text_range().start());
    let mut widened = item.to_string();
    widened.insert_str(at, &format!("{visibility} "));
    Some(widened)
}

/// What lets the module `user` have something of the module `home`. `pub(super)` is enough for the ones
/// beside that, and in a module of the root it says the same as `pub(crate)`.
pub(super) fn for_module(home: &[String], user: &[String]) -> &'static str {
    let above = home.split_last().map_or(&[][..], |(_, above)| above);
    match !above.is_empty() && user.starts_with(above) {
        true => "pub(super)",
        false => "pub(crate)",
    }
}

/// `item` with this `visibility` in the place of a narrower one. `None` for one that is as open, or
/// takes none.
pub(super) fn opened(item: &str, visibility: &str, edition: Edition) -> Option<String> {
    let file = parse(item, edition);
    let node = file
        .syntax()
        .children()
        .find(|it| ast::Item::can_cast(it.kind()))?;
    let Some(own) = node.children().find_map(ast::Visibility::cast) else {
        return with_visibility(item, visibility, edition);
    };
    let known = own.syntax().text().to_string();
    let is_narrower = !matches!(known.as_str(), "pub" | "pub(crate)") && known != visibility;
    let mut wider = item.to_string();
    wider.replace_range(range(own.syntax()), visibility);
    is_narrower.then_some(wider)
}

/// `item` with the `conditions` in front of its attributes, behind its documentation.
pub(super) fn with_conditions(item: &str, conditions: &[String], edition: Edition) -> String {
    let file = parse(item, edition);
    let mut nodes = file.syntax().children();
    let node = nodes.find(|it| ast::Item::can_cast(it.kind()));
    let first = node.and_then(|it| it.children_with_tokens().find(|it| !is_comment(it)));
    let Some(first) = first.filter(|_| !conditions.is_empty()) else {
        return item.to_string();
    };
    let at = usize::from(first.text_range().start());
    let line = super::rust_syntax::line_start(item, at);
    let ending = if item.contains("\r\n") { "\r\n" } else { "\n" };
    let indent = &item[line..at];
    let lines = conditions.iter().map(|it| format!("{it}{ending}{indent}"));
    let mut out = item.to_string();
    out.insert_str(at, &lines.collect::<String>());
    out
}

/// Blanks and comments. Those of the documentation can be tokens or nodes.
fn is_comment(element: &NodeOrToken<SyntaxNode, SyntaxToken>) -> bool {
    let text = match element {
        NodeOrToken::Node(it) if it.kind() == SyntaxKind::ATTR => return false,
        NodeOrToken::Node(it) => it.text().to_string(),
        NodeOrToken::Token(it) => it.text().to_string(),
    };
    let text = text.trim_start();
    text.is_empty() || text.starts_with("//") || text.starts_with("/*")
}

/// `item` for another folder, when it has a `pub(super)` that means another module there. With
/// `pub(crate)` those who could name it still can. A module that `is_used` goes on showing its old
/// one what it has for that alone.
pub(super) fn elsewhere(
    item: &str,
    (old, new): (&[String], &[String]),
    is_used: bool,
    edition: Edition,
) -> Option<String> {
    let file = parse(item, edition);
    let mut out = item.to_string();
    let all = file
        .syntax()
        .descendants()
        .filter_map(ast::Visibility::cast);
    for it in all.collect::<Vec<_>>().into_iter().rev() {
        let inside = it.syntax().text().to_string();
        let inside = inside.trim_start_matches("pub").trim();
        let inside = inside.trim_matches(['(', ')']);
        let inside = inside.strip_prefix("in ").unwrap_or(inside);
        let supers = inside.split("::").take_while(|it| it.trim() == "super");
        let supers = supers.count();
        // In an inline module of the item the first one leads to the item.
        let modules = it.syntax().ancestors().filter_map(ast::Module::cast);
        let inner = modules.filter(|it| it.item_list().is_some()).count();
        let is_for_around = is_used && supers > 0 && supers == inner;
        let supers = supers.saturating_sub(inner);
        let above = |module: &[String]| {
            let end = module.len().checked_sub(supers)?;
            Some(module[..end].to_vec())
        };
        let own = inside.strip_prefix("crate::");
        let is_within = own.is_none_or(|it| {
            let parts: Vec<&str> = it.split("::").map(str::trim).collect();
            parts.len() <= new.len() && parts.iter().zip(new).all(|(a, b)| a == b)
        });
        let is_same = supers == 0 || (above(old) == above(new) && above(new).is_some());
        let is_same = is_same && !is_for_around;
        if is_same && is_within {
            continue;
        }
        out.replace_range(range(it.syntax()), "pub(crate)");
    }
    (out != item).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_item_gets_pub_crate_after_its_attributes_and_docs() {
        let edition = Edition::Edition2021;
        assert_eq!(
            with_crate_visibility("fn helper() {}\n", edition).as_deref(),
            Some("pub(crate) fn helper() {}\n")
        );
        assert_eq!(
            with_crate_visibility("/// Docs.\n#[inline]\nasync fn helper() {}\n", edition)
                .as_deref(),
            Some("/// Docs.\n#[inline]\npub(crate) async fn helper() {}\n")
        );
        assert_eq!(
            with_crate_visibility("struct Shape;\n", edition).as_deref(),
            Some("pub(crate) struct Shape;\n")
        );
        for already in [
            "pub fn helper() {}\n",
            "pub(super) fn helper() {}\n",
            "impl Shape {}\n",
            "macro_rules! m { () => {} }\n",
        ] {
            assert_eq!(with_crate_visibility(already, edition), None, "{already}");
        }
    }

    /// `/// How long it is.` got `pub(crate)` behind it, and the item no documentation.
    #[test]
    fn a_visibility_and_a_condition_go_behind_the_documentation() {
        let edition = Edition::CURRENT;
        let item = "/// One.
/// Two.
#[inline]
fn f() {}
";
        assert_eq!(
            with_crate_visibility(item, edition).as_deref(),
            Some(
                "/// One.
/// Two.
#[inline]
pub(crate) fn f() {}
"
            )
        );
        let conditions = ["#[cfg(unix)]".to_string()];
        assert_eq!(
            with_conditions(item, &conditions, edition),
            "/// One.
/// Two.
#[cfg(unix)]
#[inline]
fn f() {}
"
        );
        assert_eq!(with_conditions(item, &[], edition), item);
    }

    #[test]
    fn an_item_gets_the_visibility_of_the_crate() {
        for (item, wanted) in [
            (
                "/// One.\nfn f() {}",
                Some("/// One.\npub(crate) fn f() {}"),
            ),
            (
                "#[cfg(unix)]\nmod x;",
                Some("#[cfg(unix)]\npub(crate) mod x;"),
            ),
            (
                "pub(super) const N: u8 = 1;",
                Some("pub(crate) const N: u8 = 1;"),
            ),
            ("pub(in crate::a) mod x;", Some("pub(crate) mod x;")),
            ("pub(crate) fn f() {}", None),
            ("pub fn f() {}", None),
        ] {
            let opened = opened(item, "pub(crate)", Edition::CURRENT);
            assert_eq!(opened.as_deref(), wanted);
        }
        let near = opened("fn f() {}", "pub(super)", Edition::CURRENT);
        assert_eq!(near.as_deref(), Some("pub(super) fn f() {}"));
        assert_eq!(
            opened("pub(super) fn f() {}", "pub(super)", Edition::CURRENT),
            None
        );
    }

    #[test]
    fn a_module_beside_the_other_one_needs_no_more_than_the_one_above() {
        let path = |it: &str| -> Vec<String> { it.split_whitespace().map(String::from).collect() };
        for (home, user, wanted) in [
            ("a x", "a y", "pub(super)"),
            ("a x", "a", "pub(super)"),
            ("a x", "a y z", "pub(super)"),
            ("a x", "b", "pub(crate)"),
            ("a", "b", "pub(crate)"),
            ("", "a", "pub(crate)"),
        ] {
            assert_eq!(
                for_module(&path(home), &path(user)),
                wanted,
                "{home}, {user}"
            );
        }
    }

    #[test]
    fn a_visibility_for_the_folder_is_one_for_the_crate_elsewhere() {
        let path = |it: &str| -> Vec<String> { it.split(' ').map(String::from).collect() };
        let moved = |item: &str, old: &str, new: &str| {
            elsewhere(item, (&path(old), &path(new)), false, Edition::CURRENT)
        };
        let item = "pub(super) struct A { pub(super) a: u8, pub b: u8 }";
        let wide = "pub(crate) struct A { pub(crate) a: u8, pub b: u8 }";
        assert_eq!(moved(item, "a x", "b y").as_deref(), Some(wide));
        assert_eq!(moved(item, "a x", "a y"), None);
        assert_eq!(moved("pub(crate) fn f() {}", "a x", "b y"), None);
        let nested = "mod m { pub(super) fn f() {} pub(in super::super) fn g() {} }";
        assert_eq!(moved(nested, "a x", "a y"), None);
        let used = elsewhere(nested, (&path("a x"), &path("a y")), true, Edition::CURRENT);
        let wide = "mod m { pub(crate) fn f() {} pub(in super::super) fn g() {} }";
        assert_eq!(used.as_deref(), Some(wide));
    }
}
