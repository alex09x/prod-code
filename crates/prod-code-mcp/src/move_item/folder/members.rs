/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The fields and functions of types in the module that `pub(super)` shows to its old parent.

use crate::move_item::execute::{Job, Written};
use crate::move_item::fields::wider;
use crate::move_item::rust_syntax::{range, unwrapped, visibility};
use crate::move_item::world::module_at;
use ra_ap_syntax::ast::{self, HasName};
use ra_ap_syntax::{AstNode, SyntaxNode};
use std::collections::BTreeSet;
use std::path::PathBuf;

/// Opens those that a file below the old parent has a word for.
pub(super) fn opened(job: &Job, written: &mut Written) {
    let (before, after) = (job.plan.before(), job.plan.after(&written.texts));
    let old = &job.plan.from[0];
    let moved: Vec<(&PathBuf, &PathBuf)> = job.plan.later.iter().flat_map(|it| &it.moved).collect();
    let is_near = |file: &PathBuf| !moved.iter().any(|(_, was)| *was == file);
    let nodes = before
        .nodes()
        .filter(|it| it.scope.start == 0 && it.identity == old.identity);
    let nodes = nodes.filter(|it| it.module.segments.starts_with(&old.module.segments));
    let near = nodes.filter(|it| is_near(&it.file));
    let is_letter = |it: char| it.is_alphanumeric() || it == '_';
    let mut words: BTreeSet<String> = BTreeSet::new();
    for text in near.filter_map(|it| before.text(&it.file)) {
        words.extend(text.split(|it| !is_letter(it)).map(String::from));
    }
    let mut texts = Vec::new();
    for (file, _) in &moved {
        let Some(text) = after.text(file).filter(|it| it.contains("pub(")) else {
            continue;
        };
        let mut tops = after.nodes_of(file).filter(|it| it.scope.start == 0);
        let modules = tops.next().and_then(|it| after.top(it));
        let modules = modules.map_or(Vec::new(), |it| it.siblings());
        let user = after.places(&old.identity, &old.module.segments);
        let tree = unwrapped(&text, job.edition).tree;
        let mut edits = Vec::new();
        for node in tree.syntax().descendants() {
            let Some(name) = name_of(&node).filter(|it| words.contains(it)) else {
                continue;
            };
            let own = visibility(&node);
            let is_narrow = own
                .as_ref()
                .is_some_and(|it| it.starts_with("pub(") && it != "pub(crate)");
            let Some(home) = module_at(&modules, range(&node).start).filter(|_| is_narrow) else {
                continue;
            };
            // What nobody but the module itself could name stays so.
            let paths = super::paths::Paths::of(job);
            let reach = own.as_deref().map_or(0, |it| it.matches("super").count());
            let was_open = reach == 0 || home.module().len() < paths.is.len() + reach;
            let is_open = user
                .iter()
                .all(|it| after.is_open(own.as_deref(), home, it));
            if was_open && !is_open {
                edits.extend(wider(&node, 0, "pub(crate)"));
                written.notes.push(format!(
                    "{}: `{name}` is now `pub(crate)`: `{}` can use it",
                    job.called(file),
                    old.module.absolute()
                ));
            }
        }
        if !edits.is_empty() {
            texts.push(((*file).clone(), text.to_string(), edits));
        }
    }
    for (file, mut text, edits) in texts {
        for (span, by) in edits.into_iter().rev() {
            text.replace_range(span, &by);
        }
        written.texts.insert(file, text);
    }
}

/// The name of a field or of a function in an `impl`. One without a name goes with its struct.
fn name_of(node: &SyntaxNode) -> Option<String> {
    let plain = |it: ast::Name| it.text().trim_start_matches("r#").to_string();
    if let Some(it) = ast::RecordField::cast(node.clone()) {
        return it.name().map(plain);
    }
    if ast::TupleField::can_cast(node.kind()) {
        let of = node.ancestors().find_map(ast::Struct::cast)?;
        return of.name().map(plain);
    }
    match ast::AssocItem::cast(node.clone())? {
        ast::AssocItem::Fn(it) if is_member(it.syntax()) => it.name().map(plain),
        ast::AssocItem::Const(it) if is_member(it.syntax()) => it.name().map(plain),
        _ => None,
    }
}

fn is_member(node: &SyntaxNode) -> bool {
    node.parent()
        .is_some_and(|it| ast::AssocItemList::can_cast(it.kind()))
}
