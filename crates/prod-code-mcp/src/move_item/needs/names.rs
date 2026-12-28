/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The names that the code of an item has from around it.

use crate::move_item::world::{TYPE, conditions, is_test};
use ra_ap_syntax::{AstNode, SyntaxNode, ast};
use std::collections::BTreeSet;
use std::ops::Range;

/// How the code uses a name.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::move_item) enum Role {
    Plain,
    /// In a `use`.
    Import,
    /// Alone in a pattern. It is a constant of that name there, or else a new variable.
    Pattern,
    /// In what a macro gets, which can do with it what it likes.
    Tokens,
    /// In a text: `format!("{LIMIT}")`, `#[serde(default = "port")]`.
    Text,
}

/// A path in the code of an item, such as `settings::load`.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::move_item) struct Used {
    pub parts: Vec<String>,
    /// It starts with `::`.
    pub is_global: bool,
    /// The places of its names.
    pub places: Vec<usize>,
    /// The kinds of names that the first one can be there, and the last one.
    pub kinds: u8,
    pub last: u8,
    pub role: Role,
    /// The number of inline modules around it, in what was given.
    pub depth: usize,
    /// The number of its first names that an import in a block around it has. They have the place of
    /// the one that the code writes.
    pub imported: usize,
    pub around: Around,
}

/// What the code around a name says about it, up to the next module.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::move_item) struct Around {
    /// The stars in its blocks, by their indexes in `Names::stars`, the nearest one first.
    pub stars: Vec<usize>,
    /// `#[cfg(unix)]`, or `#[cfg(test)]` for what is in a test.
    pub conditions: Vec<String>,
}

/// `use super::*;` in a block.
#[derive(Clone, Debug)]
pub(in crate::move_item) struct Star {
    pub parts: Vec<String>,
    pub is_global: bool,
    /// The place behind the statement.
    pub end: usize,
    /// The conditions of its block, and its own.
    pub conditions: Vec<String>,
    pub own: Vec<String>,
}

/// What the code has by a value or by a type, `a.take()` and `Shop::take`. A trait can bring it.
#[derive(Clone, Debug)]
pub(in crate::move_item) struct Member {
    pub name: String,
    pub at: usize,
    pub around: Around,
    /// The paths of the imports in the blocks around it, and whether they start with `::`.
    pub imports: Vec<(Vec<String>, bool)>,
}

/// What the code of an item has from around it.
#[derive(Debug, Default)]
pub(in crate::move_item) struct Names {
    pub used: Vec<Used>,
    /// The paths that start with a name which an import in a block brings, from the path of that on.
    pub by_import: Vec<Used>,
    pub members: Vec<Member>,
    /// The places of the names that an import in the same block brings.
    pub by_block: Vec<usize>,
    pub stars: Vec<Star>,
    /// The imports in its blocks.
    pub inner: Vec<Inner>,
    /// The places of the names of macros that are called.
    pub calls: BTreeSet<usize>,
    /// `size` of `$shop.size` in tokens.
    pub fields: BTreeSet<String>,
}

impl Used {
    /// Whether a name in tokens or in a text is that of an item, by the `text` around it: `MOST`,
    /// `helper(..)`, `a::b`, `at = port`, `"{LIMIT}"` and `"port"`. Variables are not among the names.
    pub fn is_named(&self, text: &str) -> bool {
        let name = self.parts[0].as_str();
        let own = self
            .places
            .first()
            .and_then(|at| Some((text.get(..*at)?, &text[*at..])));
        let own = own.and_then(|(above, it)| Some((above.trim_end(), it.strip_prefix(name)?)));
        let Some((above, behind)) = own else {
            return false;
        };
        let is_large = name.starts_with(char::is_uppercase);
        // `#[arg(default = port)]`
        let is_value = above.ends_with('=') && !above.ends_with("==");
        let is_item = is_large || is_value || behind.trim_start().starts_with(['(', ':']);
        self.role != Role::Tokens || is_item
    }

    /// The same for the module that a file has at `depth`, when it stands in one in the body of a function
    /// there: `super::super::a::take` is `self::super::a::take`. `None` for what does not lead out of that.
    pub fn outside(&self, depth: usize) -> Option<Used> {
        let inner = self.depth.saturating_sub(depth);
        if inner == 0 || self.is_global || self.parts[0] == "crate" {
            return Some(self.clone());
        }
        let supers = self.parts.iter().take_while(|it| *it == "super").count();
        if supers < inner || self.places.len() != self.parts.len() {
            return None;
        }
        let mut own = self.clone();
        own.parts.splice(..inner, ["self".to_string()]);
        own.places.drain(1..inner);
        Some(own)
    }

    /// Whether it is the name of a macro in a call, as `names` tell.
    pub fn is_called(&self, names: &Names) -> bool {
        self.role != Role::Import
            && self
                .places
                .last()
                .is_some_and(|it| names.calls.contains(it))
    }
}

/// An import in a block, or a part of one.
#[derive(Clone, Debug)]
pub(in crate::move_item) struct Inner {
    /// The whole path, also when it goes by another import of the block.
    pub parts: Vec<String>,
    pub is_global: bool,
    /// The name that it brings. A star has a number in `Names::stars`.
    pub local: Option<String>,
    pub star: Option<usize>,
    /// Its place, and that of its block.
    pub span: Range<usize>,
    pub block: Range<usize>,
    /// `#[cfg(unix)]` of that.
    pub conditions: Vec<String>,
}

/// The names in `item`. A name alone in a pattern counts only if `is_constant` says so.
pub(in crate::move_item) fn names(item: &SyntaxNode, is_constant: &dyn Fn(&str) -> bool) -> Names {
    found_by(is_constant, |walker| walker.visit(item))
}

/// The names in what a macro of `macro_rules!` writes. They are those of whoever calls it.
pub(in crate::move_item) fn names_in_rules(rules: &ast::MacroRules) -> Names {
    let list = rules.token_tree();
    found_by(&|_| false, |walker| {
        list.iter().for_each(|it| walker.rules(it));
    })
}

fn found_by(is_constant: &dyn Fn(&str) -> bool, read: impl FnOnce(&mut Walker)) -> Names {
    let mut walker = Walker {
        is_constant,
        locals: Vec::new(),
        stars: Vec::new(),
        conditions: Vec::new(),
        depth: 0,
        shift: 0,
        is_unsure: false,
        found: Names::default(),
    };
    read(&mut walker);
    let mut found = walker.found;
    found.used.sort_by_key(|it| it.places[0]);
    found
}

/// A name that the item declares itself, or that an import in one of its blocks brings.
pub(super) struct Local {
    pub name: String,
    pub kinds: u8,
    /// The path of the import, and whether it starts with `::`.
    pub import: Option<(Vec<String>, bool)>,
}

pub(super) struct Walker<'w> {
    pub is_constant: &'w dyn Fn(&str) -> bool,
    pub locals: Vec<Local>,
    pub stars: Vec<usize>,
    pub conditions: Vec<String>,
    pub depth: usize,
    /// How far the places in a text that is read on its own are from those in the file.
    pub shift: isize,
    /// A macro gets the names, and nobody here knows what it does with them.
    pub is_unsure: bool,
    pub found: Names,
}

/// `#[cfg(unix)]` of the code at `node`.
fn conditions_of(node: &SyntaxNode) -> Vec<String> {
    // Documentation can stand between them.
    let own = node.children().filter_map(ast::Attr::cast);
    let own: Vec<String> = own.map(|it| it.syntax().text().to_string()).collect();
    let test = is_test(&own).then(|| "#[cfg(test)]".to_string());
    conditions(&own).cloned().chain(test).collect()
}

impl Walker<'_> {
    /// The place in the file of what stands at `at` in the text that is read.
    pub fn at(&self, at: usize) -> usize {
        at.checked_add_signed(self.shift).unwrap_or(at)
    }

    pub fn declare(&mut self, name: String, kinds: u8) {
        self.locals.push(Local {
            name,
            kinds,
            import: None,
        });
    }

    fn around(&self) -> Around {
        Around {
            stars: self.stars.iter().rev().copied().collect(),
            conditions: self.conditions.clone(),
        }
    }

    pub fn member(&mut self, name: String, at: usize) {
        let imports = self.locals.iter().filter_map(|it| it.import.clone());
        self.found.members.push(Member {
            name,
            at: self.at(at),
            around: self.around(),
            imports: imports.collect(),
        });
    }

    /// What the first name of a path is in the blocks around it. The import `itself` is no way there.
    pub fn local(&self, name: &str, kinds: u8, itself: Option<&[String]>) -> Option<&Local> {
        let is_other = |it: &Local| match &it.import {
            Some((path, _)) => itself != Some(path.as_slice()),
            None => true,
        };
        let mut locals = self.locals.iter().rev();
        locals.find(|it| it.name == name && it.kinds & kinds != 0 && is_other(it))
    }

    /// A path in the text that is read, with the places of its names there and what the last one can be.
    pub fn add(
        &mut self,
        (parts, places): (Vec<String>, Vec<usize>),
        is_global: bool,
        (last, role): (u8, Role),
    ) {
        let kinds = if parts.len() > 1 { TYPE } else { last };
        let itself = (role == Role::Import).then(|| parts.clone());
        let places: Vec<usize> = places.into_iter().map(|it| self.at(it)).collect();
        let role = match role {
            Role::Plain | Role::Pattern if self.is_unsure => Role::Tokens,
            role => role,
        };
        let own = match parts.first().map_or("", String::as_str) {
            "" | "_" | "Self" => return,
            "self" if parts.len() == 1 => return,
            "self" | "crate" | "super" => None,
            _ if is_global => None,
            name => self.local(name, kinds, itself.as_deref()),
        };
        let own = own.map(|it| it.import.clone());
        let mut used = Used {
            parts,
            is_global,
            places,
            kinds,
            last,
            role,
            depth: self.depth,
            imported: 0,
            around: self.around(),
        };
        let Some(own) = own else {
            return self.found.used.push(used);
        };
        // A variable, or something that the item has in itself.
        let Some((path, is_global)) = own else {
            return;
        };
        self.found.by_block.push(used.places[0]);
        if used.parts.len() > 1 {
            let start = vec![used.places[0]; path.len()];
            used.imported = path.len();
            used.is_global = is_global;
            used.parts.splice(..1, path);
            used.places.splice(..1, start);
            self.found.by_import.push(used);
        }
    }

    /// Runs `inner`, and forgets the names that it has declared.
    pub fn within(&mut self, inner: impl FnOnce(&mut Self)) {
        let (locals, stars) = (self.locals.len(), self.stars.len());
        inner(self);
        self.locals.truncate(locals);
        self.stars.truncate(stars);
    }

    pub fn visit(&mut self, node: &SyntaxNode) {
        let known = self.conditions.len();
        self.conditions.extend(conditions_of(node));
        self.enter(node);
        self.conditions.truncate(known);
    }
}
