/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Items that stand in the call of a macro such as `cfg_if!` or `cfg_net! { pub mod net; }`. They are
//! items of the module around it, and the syntax tree of the file has only words there.

use super::{behind_comments, parse, range};
use crate::move_item::world::{attributes, is_condition, sum};
use ra_ap_syntax::{AstNode, Edition, SourceFile, SyntaxNode, ast};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

/// The code of a file as it would be without such macros, at the same places.
#[derive(Clone)]
pub(crate) struct Unwrapped {
    pub tree: SourceFile,
    /// The parts that stood in a macro, with the conditions `#[cfg(..)]` that it has for them.
    pub blocks: Rc<Vec<(Range<usize>, Vec<String>)>>,
}

/// The texts that were read last. A move looks at each of its files many times.
type Known = HashMap<(u64, usize, Edition), Unwrapped>;

/// The most of them.
const MOST_KNOWN: usize = 200;

thread_local! {
    static KNOWN: RefCell<Known> = RefCell::default();
}

impl Unwrapped {
    /// The conditions that the macros around a place have.
    pub fn conditions_at(&self, at: usize) -> Vec<String> {
        let around = self.blocks.iter().filter(|(it, _)| it.contains(&at));
        around.flat_map(|(_, own)| own.clone()).collect()
    }
}

/// How deep the macros are looked into that stand in each other.
const MOST_DEPTH: usize = 4;

pub(crate) fn unwrapped(text: &str, edition: Edition) -> Unwrapped {
    let key = (sum(text), text.len(), edition);
    if let Some(known) = KNOWN.with_borrow(|it| it.get(&key).cloned()) {
        return known;
    }
    let found = read(text, edition);
    KNOWN.with_borrow_mut(|it| {
        if it.len() >= MOST_KNOWN {
            it.clear();
        }
        it.insert(key, found.clone());
    });
    found
}

fn read(text: &str, edition: Edition) -> Unwrapped {
    let mut tree = parse(text, edition);
    let mut blocks = Vec::new();
    let mut plain: Option<Vec<u8>> = None;
    for _ in 0..MOST_DEPTH {
        let mut is_changed = false;
        for call in calls(tree.syntax()) {
            let known = plain.as_deref().unwrap_or(text.as_bytes());
            let known = std::str::from_utf8(known).unwrap_or(text);
            let Some(own) = blocks_of(&call, known, edition) else {
                continue;
            };
            let whole = behind_comments(call.syntax())..range(call.syntax()).end;
            let bytes = plain.get_or_insert_with(|| text.as_bytes().to_vec());
            for at in whole {
                let is_kept = bytes[at] == b'\n' || own.iter().any(|(it, _)| it.contains(&at));
                if !is_kept {
                    bytes[at] = b' ';
                }
            }
            blocks.extend(own);
            is_changed = true;
        }
        let Some(known) = plain.as_deref().filter(|_| is_changed) else {
            break;
        };
        let Ok(known) = std::str::from_utf8(known) else {
            break;
        };
        tree = parse(known, edition);
    }
    Unwrapped {
        tree,
        blocks: Rc::new(blocks),
    }
}

/// The calls that stand in the place of items.
fn calls(tree: &SyntaxNode) -> Vec<ast::MacroCall> {
    let calls = tree.descendants().filter_map(ast::MacroCall::cast);
    let is_item = |it: &ast::MacroCall| {
        it.syntax().parent().is_some_and(|it| {
            ast::SourceFile::can_cast(it.kind()) || ast::ItemList::can_cast(it.kind())
        })
    };
    calls.filter(is_item).collect()
}

/// The parts of what the macro gets that are items. `None` when it gets something else.
fn blocks_of(
    call: &ast::MacroCall,
    text: &str,
    edition: Edition,
) -> Option<Vec<(Range<usize>, Vec<String>)>> {
    let tree = call.token_tree()?;
    let whole = range(tree.syntax());
    if !text[whole.clone()].starts_with('{') || whole.len() < 2 {
        return None;
    }
    let name = call.path()?.segment()?.name_ref()?.text().to_string();
    let mut own = attributes(call);
    own.retain(|it| is_condition(it));
    let branches = match name.as_str() {
        "cfg_if" => branches(&tree)?,
        "cfg_select" => arms(&tree, text)?,
        // Nobody here knows what it asks for, and that is something of its own.
        _ => {
            let unknown = format!("#[cfg({name}{UNKNOWN})]");
            vec![(whole.start + 1..whole.end - 1, vec![unknown])]
        }
    };
    let are_items = branches
        .iter()
        .all(|(it, _)| are_items(&text[it.clone()], edition));
    let is_empty = branches
        .iter()
        .all(|(it, _)| text[it.clone()].trim().is_empty());
    if !are_items || is_empty {
        return None;
    }
    let blocks = branches.into_iter().map(|(span, conditions)| {
        let all = own.iter().cloned().chain(conditions);
        (span, all.collect())
    });
    Some(blocks.collect())
}

/// Behind the name of a macro in the place of what it asks for. No line can have such a condition.
pub(super) const UNKNOWN: &str = "__macro";

/// Whether `#[cfg(..)]` can be written, and is not that of a macro which nobody here knows.
pub(crate) fn is_known(condition: &str) -> bool {
    !condition.contains(UNKNOWN)
}

/// `cfg_net!`, which has such a condition.
pub(crate) fn macro_of(condition: &str) -> String {
    let name = condition.trim_start_matches("#[cfg(").split(UNKNOWN).next();
    format!("{}!", name.unwrap_or_default())
}

/// Whether the text has items and nothing else.
fn are_items(text: &str, edition: Edition) -> bool {
    let parse = SourceFile::parse(text, edition);
    let file = parse.tree();
    let mut children = file.syntax().children();
    parse.errors().is_empty() && children.all(|it| ast::Item::can_cast(it.kind()))
}

/// The blocks of `unix => { .. } _ => { .. }`.
fn arms(tree: &ast::TokenTree, text: &str) -> Option<Vec<(Range<usize>, Vec<String>)>> {
    let mut found = Vec::new();
    let mut others: Vec<String> = Vec::new();
    let mut start = range(tree.syntax()).start + 1;
    for node in tree.syntax().children() {
        let span = range(&node);
        if !text[span.clone()].starts_with('{') {
            continue;
        }
        let asked = text[start..span.start].trim().trim_start_matches(',');
        let asked = asked.trim().strip_suffix("=>")?.trim().to_string();
        let own = (asked != "_").then_some(asked);
        let conditions = others.iter().map(|it| format!("#[cfg(not({it}))]"));
        let conditions = conditions.chain(own.iter().map(|it| format!("#[cfg({it})]")));
        found.push((span.start + 1..span.end - 1, conditions.collect()));
        others.extend(own);
        start = span.end;
    }
    (!found.is_empty()).then_some(found)
}

/// The blocks of `if #[cfg(unix)] { .. } else if #[cfg(windows)] { .. } else { .. }`.
fn branches(tree: &ast::TokenTree) -> Option<Vec<(Range<usize>, Vec<String>)>> {
    let mut found = Vec::new();
    // What the branches before this one have asked for.
    let mut others: Vec<String> = Vec::new();
    let mut asked: Option<String> = None;
    for it in tree.syntax().children_with_tokens() {
        let Some(node) = it.as_node() else { continue };
        let text = node.text().to_string();
        let span = range(node);
        if let Some(inside) = text.strip_prefix('[').and_then(|it| it.strip_suffix(']')) {
            let inside = inside.trim().strip_prefix("cfg")?.trim();
            asked = Some(
                inside
                    .strip_prefix('(')?
                    .strip_suffix(')')?
                    .trim()
                    .to_string(),
            );
        } else if text.starts_with('{') {
            let own = asked.take();
            let conditions = others.iter().map(|it| format!("#[cfg(not({it}))]"));
            let conditions = conditions.chain(own.iter().map(|it| format!("#[cfg({it})]")));
            found.push((span.start + 1..span.end - 1, conditions.collect()));
            others.extend(own);
        }
    }
    (!found.is_empty()).then_some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_in_a_macro_are_items_of_the_module() {
        let text = "cfg_if::cfg_if! {\n    if #[cfg(unix)] { mod a; } else if #[cfg(windows)] {\n        \
                    #[path = \"é.rs\"]\n        mod b;\n    } else { pub use c::d; }\n}\n\
                    #[cfg(net)]\ncfg_net! { cfg_if! { if #[cfg(x)] { fn e() {} } } }\n\
                    tags! { ONE = 1 }\nthread_local!(static A: u8 = 1);\nmod f { cfg_g! { mod h; } }\n";
        let found = unwrapped(text, Edition::CURRENT);
        let items = found
            .tree
            .syntax()
            .descendants()
            .filter_map(ast::Item::cast);
        let told = items.map(|it| {
            let start = behind_comments(it.syntax());
            let text = &text[start..range(it.syntax()).end];
            let text: Vec<&str> = text.split_whitespace().collect();
            format!("{} {}", text.join(" "), found.conditions_at(start).concat())
        });
        let told: Vec<String> = told.collect();
        assert_eq!(
            told,
            [
                "mod a; #[cfg(unix)]",
                "#[path = \"é.rs\"] mod b; #[cfg(not(unix))]#[cfg(windows)]",
                "pub use c::d; #[cfg(not(unix))]#[cfg(not(windows))]",
                "fn e() {} #[cfg(net)]#[cfg(cfg_net__macro)]#[cfg(x)]",
                "tags! { ONE = 1 } ",
                "thread_local!(static A: u8 = 1); ",
                "mod f { cfg_g! { mod h; } } ",
                "mod h; #[cfg(cfg_g__macro)]",
            ]
        );
        let text = "cfg_select! { feature = \"a\" => { mod a; } _ => { mod b; } }";
        let found = unwrapped(text, Edition::CURRENT);
        let at = |name: &str| found.conditions_at(text.find(name).unwrap()).concat();
        assert_eq!(at("mod a"), "#[cfg(feature = \"a\")]");
        assert_eq!(at("mod b"), "#[cfg(not(feature = \"a\"))]");
        let of = |it: &str| super::super::condition_of(&[it.to_string()]).to_string();
        assert_eq!(of("#[cfg(cfg_net__macro)]"), "cfg_net!");
        let parts = super::super::parts("cfg_net! { mod a; }", Edition::CURRENT);
        assert_eq!(parts[0].declarations[0].condition.to_string(), "cfg_net!");
        assert!(
            unwrapped("fn a() { b! { fn c() {} } }", Edition::CURRENT)
                .blocks
                .is_empty()
        );
    }
}
