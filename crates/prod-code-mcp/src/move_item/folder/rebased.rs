/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The paths in a file of the module that lead out of that by `super`.

use crate::move_item::callers::doc_links::{Spelled, links as links_of};
use crate::move_item::callers::doc_text::pages;
use crate::move_item::callers::in_macros::modules_around;
use crate::move_item::needs::{Names, Used, names, names_in_rules};
use crate::move_item::rust_syntax::{range, unwrapped};
use crate::move_module::rewrite_reference;
use anyhow::{Context, Result};
use ra_ap_syntax::ast::HasName;
use ra_ap_syntax::{AstNode, Edition, SyntaxNode, T, ast};
use std::collections::BTreeMap;
use std::ops::Range;

/// The macros of `macro_rules!` in a text that make a text of what they get.
pub(crate) fn literal(text: &str, edition: Edition) -> Vec<String> {
    if !text.contains("stringify!") {
        return Vec::new();
    }
    let tree = unwrapped(text, edition).tree;
    let rules = tree.syntax().descendants();
    let rules = rules.filter_map(ast::MacroRules::cast);
    let rules = rules.filter(|it| it.syntax().text().to_string().contains("stringify!"));
    let names = rules.filter_map(|it| Some(it.name()?.text().to_string()));
    names.collect()
}

/// The text of a file with such paths from the crate on, and their number. The file is the module `own`
/// in the one of the path `was`, which becomes `is`. What the `literal` macros get stays as it is.
pub(crate) fn rebased(
    text: &str,
    own: &[String],
    (was, is): (&[String], &[String]),
    (literal, edition): (&[String], Edition),
) -> Result<(String, usize)> {
    let depth = own.len() - was.len();
    let whole = with_whole_supers(text, (was, depth), edition)?;
    let text = whole.as_str();
    let view = unwrapped(text, edition);
    let code = names(view.tree.syntax(), &|_| false);
    let token = |at: usize| {
        let at = (at as u32).into();
        view.tree.syntax().token_at_offset(at).right_biased()
    };
    let is_literal = |at: usize| {
        let around = token(at).into_iter().flat_map(|it| it.parent_ancestors());
        let mut calls = around.filter_map(ast::MacroCall::cast);
        calls.any(|it| {
            let name = it.path().and_then(|it| it.segment()?.name_ref());
            let name = name.map_or(String::new(), |it| it.text().to_string());
            name == "stringify" || literal.contains(&name)
        })
    };
    let mut edits: BTreeMap<usize, (Range<usize>, String)> = BTreeMap::new();
    let mut count = 0;
    let of_macros = of_macros(view.tree.syntax(), &code);
    for used in code.used.iter().chain(&of_macros) {
        // `self::super::x` is `super::x`.
        let own = usize::from(used.parts[0] == "self");
        let words = used.parts[own..].iter();
        let supers = words.take_while(|it| *it == "super").count();
        let count_of = own + supers;
        let up = supers.checked_sub(used.depth + depth);
        let up = up.filter(|it| *it > 0 && !is_literal(used.places[0]));
        let Some(up) = up else { continue };
        anyhow::ensure!(
            up <= was.len(),
            "`{}` leads out of the crate; nothing was written",
            used.parts.join("::")
        );
        let above = was[..was.len() - up].iter().cloned();
        let path: Vec<String> = ["crate".to_string()].into_iter().chain(above).collect();
        // The others go one by one, as comments can stand between them.
        for at in &used.places[1..count_of] {
            let sign = token(*at).into_iter().flat_map(|it| {
                let above = std::iter::successors(it.prev_token(), |it| it.prev_token());
                let above = above.take_while(|it| !matches!(it.kind(), T![super] | T![self]));
                above.filter(|it| matches!(it.kind(), T![::] | T![:]))
            });
            let sign = sign.map(|it| {
                let span = it.text_range();
                usize::from(span.start())..usize::from(span.end())
            });
            let own = *at..*at + "super".len();
            edits.extend(sign.chain([own]).map(|it| (it.start, (it, String::new()))));
        }
        let first = used.places[0]..used.places[0] + used.parts[0].len();
        count += usize::from(
            edits
                .insert(first.start, (first, path.join("::")))
                .is_none(),
        );
    }
    // "[`super::x`]" in the documentation
    let written = links(text, edition);
    let written = written.into_iter().filter_map(|(span, supers, nested)| {
        let up = supers.checked_sub(nested + depth);
        let up = up.filter(|it| *it > 0 && *it <= was.len())?;
        let above = was[..was.len() - up].iter().cloned();
        let path: Vec<String> = ["crate".to_string()].into_iter().chain(above).collect();
        Some((span.start, (span, path.join("::"))))
    });
    edits.extend(written);
    // `pub(in crate::a)` has to name a module above.
    let nodes = view.tree.syntax().descendants();
    for it in nodes.filter_map(ast::Visibility::cast) {
        let words: String = it.syntax().text().to_string();
        let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
        let path = words.strip_prefix("pub(in ");
        let Some(path) = path.and_then(|it| it.strip_suffix(')')) else {
            continue;
        };
        let around = it.syntax().ancestors().filter_map(ast::Module::cast);
        let around = around.filter(|it| it.item_list().is_some());
        let around = around.filter_map(|it| Some(it.name()?.text().to_string()));
        let mut inner: Vec<String> = around.collect();
        inner.reverse();
        let whole = [own, &inner].concat();
        let words: Vec<&str> = path.split("::").map(str::trim).collect();
        let words = words.strip_prefix(&["self"]).unwrap_or(&words);
        let supers = words.iter().take_while(|it| **it == "super").count();
        // A restriction to the module's immediate parent moves with that parent,
        // just like pub(super) at the top of the file.
        if was.len() == is.len() && supers == depth + inner.len() + 1 && supers == words.len() {
            continue;
        }
        let path: Vec<&str> = match words.strip_prefix(&["crate"]) {
            Some(path) => path.to_vec(),
            // `pub(in super::super)` leads further up than `pub(super)` does.
            None if supers > 1 && supers <= whole.len() && whole.len() - supers < was.len() => {
                let above = whole[..whole.len() - supers].iter().map(String::as_str);
                above.chain(words[supers..].iter().copied()).collect()
            }
            None => continue,
        };
        let is_above = is.len() >= path.len() && is.iter().zip(&path).all(|(a, b)| a == b);
        let span = range(it.syntax());
        if path.len() >= was.len() && was.iter().zip(&path).all(|(a, b)| a == b) {
            // The module itself, or one in it.
            let rest = path[was.len()..].iter().map(|it| it.to_string());
            let path: Vec<String> = is.iter().cloned().chain(rest).collect();
            let by = format!("pub(in crate::{})", path.join("::"));
            edits.insert(span.start, (span, by));
        } else if path.len() < was.len() && !is_above {
            edits.insert(span.start, (span, "pub(crate)".to_string()));
        } else if supers > 0 {
            let start = ["crate"].into_iter().chain(path);
            let by = start.collect::<Vec<_>>().join("::");
            edits.insert(span.start, (span, format!("pub(in {by})")));
        }
    }
    let mut out = text.to_string();
    for (span, by) in edits.into_values().rev() {
        out.replace_range(span, &by);
    }
    Ok((out, count))
}

/// `text` with a statement of its own for each name in the braces of an import that goes further up than
/// these: `use crate::K;` for the first one in `use super::{super::K, e};`.
fn with_whole_supers(
    text: &str,
    (was, depth): (&[String], usize),
    edition: Edition,
) -> Result<String> {
    let mut out = text.to_string();
    while out.contains("{super") || out.contains("super::{") {
        let tree = unwrapped(&out, edition).tree;
        let code = names(tree.syntax(), &|_| false);
        // The one that goes up the most has its braces in those of the others.
        let one = code.used.iter().filter_map(|used| {
            let own = usize::from(used.parts[0] == "self");
            let words = used.parts[own..].iter();
            let supers = words.take_while(|it| *it == "super").count();
            let up = supers
                .checked_sub(used.depth + depth)
                .filter(|it| *it > 0)?;
            let last = *used.places.get((own + supers).checked_sub(1)?)?;
            let is_split = out.get(used.places[0]..last)?.contains('{');
            let above = was.get(..was.len().checked_sub(up)?)?.iter().cloned();
            let path: Vec<String> = ["crate".to_string()].into_iter().chain(above).collect();
            is_split.then(|| (up, last, path.join("::")))
        });
        let one = one.max_by_key(|(up, ..)| *up);
        let Some((_, at, path)) = one else { break };
        let changed = rewrite_reference(&out, at, &path, edition);
        out = changed.filter(|it| *it != out).with_context(|| {
            format!("cannot give `{path}` an import of its own; nothing was written")
        })?;
    }
    Ok(out)
}

/// The paths in the macros of the file that only their own module calls. Those of others are paths of
/// whoever calls them.
fn of_macros(tree: &SyntaxNode, code: &Names) -> Vec<Used> {
    let modules_of = |node: &SyntaxNode| -> Vec<Range<usize>> {
        let around = node.ancestors().skip(1).filter_map(ast::Module::cast);
        let around = around.filter(|it| it.item_list().is_some());
        around.map(|it| range(it.syntax())).collect()
    };
    let mut found = Vec::new();
    for rules in tree.descendants().filter_map(ast::MacroRules::cast) {
        let (Some(name), Some(list)) = (rules.name(), rules.token_tree()) else {
            continue;
        };
        let around = modules_of(rules.syntax());
        let calls = code.used.iter().filter(|it| it.is_called(code));
        let calls = calls.filter(|it| it.parts.last().is_some_and(|it| name.text() == it.as_str()));
        let mut calls = calls.filter_map(|it| {
            let token = tree
                .token_at_offset((it.places[0] as u32).into())
                .right_biased()?;
            Some(modules_of(&token.parent()?))
        });
        let first = calls.next();
        if first.as_ref() != Some(&around) || !calls.all(|it| it == around) {
            continue;
        }
        let own = names_in_rules(&rules).used.into_iter();
        found.extend(own.map(|mut it| {
            it.depth += around.len() + modules_around(list.syntax(), it.places[0]);
            it
        }));
    }
    found
}

/// The links in the documentation that start with `super`: the place of these words, their number, and
/// that of the inline modules around the text.
fn links(text: &str, edition: Edition) -> Vec<(Range<usize>, usize, usize)> {
    if !text.contains("super::") {
        return Vec::new();
    }
    let tree = unwrapped(text, edition).tree;
    let all = pages(text, edition).into_iter();
    let all = all.flat_map(|page| links_of(text, &page));
    let found = all.filter_map(|link| {
        let spelled = Spelled::new(&text[link.path.clone()]);
        let words = spelled.parts.iter().take_while(|(it, _)| it == "super");
        let words: Vec<_> = words.collect();
        let (first, last) = (words.first()?, words.last()?);
        let at = link.path.start;
        let token = tree
            .syntax()
            .token_at_offset((at as u32).into())
            .right_biased()?;
        // The text above `mod inner { .. }` stands outside of it.
        let lists = token.parent_ancestors().filter_map(ast::ItemList::cast);
        let nested = lists.filter(|it| {
            it.syntax()
                .parent()
                .is_some_and(|it| ast::Module::can_cast(it.kind()))
        });
        Some((
            at + first.1.start..at + last.1.end,
            words.len(),
            nested.count(),
        ))
    });
    found.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_out_of_the_module_starts_from_the_crate_on() {
        let parts = |it: &str| -> Vec<String> { it.split("::").map(String::from).collect() };
        let of = |text: &str, own: &str| {
            let (was, is) = (parts("a::b"), parts("c::b"));
            let how = (["text".to_string()], Edition::CURRENT);
            rebased(text, &parts(own), (&was, &is), (&how.0, how.1)).unwrap()
        };
        for (own, text, wanted) in [
            (
                "a::b",
                "use super::{x, y::z};\nfn f() { super::x(super::super::q) }\n",
                "use crate::a::{x, y::z};\nfn f() { crate::a::x(crate::q) }\n",
            ),
            (
                "a::b",
                "mod tests {\n    use super::super::x;\n    use super::*;\n}\n",
                "mod tests {\n    use crate::a::x;\n    use super::*;\n}\n",
            ),
            (
                "a::b",
                "fn f() { super /* one */ :: super /* two */ :: x(); }\n",
                "fn f() { crate /* one */   /* two */ :: x(); }\n",
            ),
            (
                "a::b",
                "fn f() { stringify!(super::x); text!(super::x); vec![super::x] }\n",
                "fn f() { stringify!(super::x); text!(super::x); vec![crate::a::x] }\n",
            ),
            (
                "a::b::c",
                "fn f() { assert_eq!(super::super::x(), super::y() * 2) }\n",
                "fn f() { assert_eq!(crate::a::x(), super::y() * 2) }\n",
            ),
            (
                "a::b",
                "pub(super) fn f() {}\npub(in crate::a) fn g() {}\npub(in crate) fn h() {}\n",
                "pub(super) fn f() {}\npub(crate) fn g() {}\npub(in crate) fn h() {}\n",
            ),
            (
                "a::b",
                "use super::{super::k, e, super::{f, g::h}};\n",
                "use crate::a::{e};\nuse crate::k;\nuse crate::{f, g::h};\n",
            ),
            (
                "a::b",
                "struct A { pub(in crate::a::b) a: u8 }\nuse self::super::{x, y};\n",
                "struct A { pub(in crate::c::b) a: u8 }\nuse crate::a::{x, y};\n",
            ),
        ] {
            assert_eq!(of(text, own).0, wanted);
        }
        assert_eq!(of("use super::{x, y::z};\n", "a::b").1, 1);
        let docs = "//! See [`super::x`] and [y](super::super::y).\n/// Of [`super::x`].\nmod inner {\n    /// [`super::x`] [`super::super::x`]\n    fn f() {}\n}\n";
        let wanted = "//! See [`crate::a::x`] and [y](crate::y).\n/// Of [`crate::a::x`].\nmod inner {\n    /// [`super::x`] [`crate::a::x`]\n    fn f() {}\n}\n";
        assert_eq!(of(docs, "a::b").0, wanted);
        let text = "use super::{super::{k, super::d::f}, e};\npub(in super::super) fn g() {}\n";
        let (was, is) = (parts("x::a::b"), parts("c::b"));
        let how = (&[][..], Edition::CURRENT);
        assert_eq!(
            rebased(text, &was, (&was, &is), how).unwrap().0,
            "use crate::x::a::{e};\nuse crate::x::{k};\nuse crate::d::f;\npub(crate) fn g() {}\n"
        );
        let far = "use super::super::super::x;";
        let (was, is) = (parts("a::b"), parts("b"));
        assert!(rebased(far, &was, (&was, &is), (&[], Edition::CURRENT)).is_err());
    }

    #[test]
    fn a_macro_can_make_a_text_of_what_it_gets() {
        let text = "macro_rules! text { ($it:path) => { stringify!($it) }; }\nmacro_rules! two { () => { 2 }; }\n";
        assert_eq!(literal(text, Edition::CURRENT), ["text"]);
        assert!(literal("macro_rules! two { () => { 2 }; }", Edition::CURRENT).is_empty());
    }
}
