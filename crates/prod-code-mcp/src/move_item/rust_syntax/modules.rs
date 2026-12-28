/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The modules that a file has and declares.

use super::configuration::{self, Condition};
use super::{behind_comments, line_end, line_start, own_start, parse, range, unwrapped};
use ra_ap_syntax::ast::HasName;
use ra_ap_syntax::{AstNode, Edition, ast};
use std::ops::Range;

/// All modules of a file.
pub(crate) fn parts(text: &str, edition: Edition) -> Vec<Part> {
    let mut found = Vec::new();
    let view = unwrapped(text, edition);
    let mut next = vec![view.tree.syntax().clone()];
    while let Some(node) = next.pop() {
        let modules: Vec<ast::Module> = node.children().filter_map(ast::Module::cast).collect();
        let lists = modules.iter().filter_map(|it| it.item_list());
        next.extend(lists.map(|it| it.syntax().clone()));
        found.push(Part {
            scope: range(&node),
            condition: configuration::inner(&node),
            declarations: modules
                .into_iter()
                .filter_map(|it| {
                    let around = view.conditions_at(behind_comments(it.syntax()));
                    let start = own_start(text, it.syntax());
                    let mut found = declared(it)?;
                    found.start = start;
                    if !around.is_empty() {
                        found.condition = found.condition.and(&super::condition_of(&around));
                    }
                    Some(found)
                })
                .collect(),
        });
    }
    found
}

pub(super) fn declared(module: ast::Module) -> Option<Declaration> {
    let name = module.name()?;
    let metadata = configuration::module(&module);
    Some(Declaration {
        name: name.text().to_string(),
        span: range(module.syntax()),
        start: behind_comments(module.syntax()),
        name_at: range(name.syntax()).start,
        path: metadata.path,
        cfg_paths: metadata.alternatives,
        unresolvable_path: metadata.unresolved,
        condition: metadata.condition,
        inline: module.item_list().map(|items| range(items.syntax())),
    })
}

pub(crate) fn declarations(text: &str, scope: Range<usize>, edition: Edition) -> Vec<Declaration> {
    let tree = parse(text, edition);
    let container = tree.syntax().descendants().find(|n| {
        range(n) == scope
            && (ast::SourceFile::can_cast(n.kind()) || ast::ItemList::can_cast(n.kind()))
    });
    let Some(container) = container else {
        return Vec::new();
    };
    container
        .children()
        .filter_map(ast::Module::cast)
        .filter_map(declared)
        .collect()
}

/// The name of the module in a file of the name: `r#type` for `type`, which is a word of the language.
pub(crate) fn module_name(stem: &str, edition: Edition) -> Option<String> {
    let both = [stem.to_string(), format!("r#{stem}")];
    both.into_iter().find(|name| {
        let line = format!("mod {name};");
        let parsed = ra_ap_syntax::SourceFile::parse(&line, edition);
        parsed.errors().is_empty() && declarations(&line, 0..line.len(), edition).len() == 1
    })
}

/// The places that the file of the module `name` can have below the one with this folder.
pub(crate) fn files_of(folder: &std::path::Path, name: &str) -> [std::path::PathBuf; 2] {
    let name = name.trim_start_matches("r#");
    [
        folder.join(format!("{name}.rs")),
        folder.join(name).join("mod.rs"),
    ]
}

/// The same with those that stand in `cfg_if!` or another such macro there.
pub(crate) fn all_declarations(
    text: &str,
    scope: Range<usize>,
    edition: Edition,
) -> Vec<Declaration> {
    let own = parts(text, edition).into_iter();
    let mut own = own.filter(|it| it.scope == scope);
    own.next().map_or(Vec::new(), |it| it.declarations)
}

pub(crate) fn declaration(text: &str, name: &str) -> Option<(usize, usize, String)> {
    declaration_in(text, name, Edition::CURRENT)
}

fn declaration_in(text: &str, name: &str, edition: Edition) -> Option<(usize, usize, String)> {
    let decl = declarations(text, 0..text.len(), edition)
        .into_iter()
        .find(|d| d.name == name && d.inline.is_none())?;
    let end = line_end(text, decl.span.end);
    let start = line_start(text, decl.span.start);
    let start = if text[start..decl.span.start].trim().is_empty() {
        start
    } else {
        decl.span.start
    };
    Some((
        start,
        end,
        text[line_start(text, decl.name_at)..end]
            .trim_end()
            .to_string(),
    ))
}

/// Only immediate module children of this lexical scope, never a nested same-name match.
/// What a file has in one of its modules: that of the file, or one in braces.
pub(crate) struct Part {
    pub scope: Range<usize>,
    /// `#![cfg(unix)]` in it.
    pub condition: Condition,
    pub declarations: Vec<Declaration>,
}

#[derive(Clone, Debug)]
pub(crate) struct Declaration {
    pub name: String,
    pub span: Range<usize>,
    /// Where it starts with the comments that are about it alone.
    pub start: usize,
    pub name_at: usize,
    pub path: Option<String>,
    pub cfg_paths: Vec<String>,
    pub unresolvable_path: bool,
    pub condition: Condition,
    pub inline: Option<Range<usize>>,
}
