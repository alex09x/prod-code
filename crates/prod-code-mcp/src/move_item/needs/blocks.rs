/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The names that the items and the imports of a block bring.

use super::names::{Inner, Local, Star, Walker};
use crate::move_item::rust_syntax::range;
use crate::move_item::world::{Leaf, TYPE, attributes, conditions, kinds, leaves};
use ra_ap_syntax::{AstNode, ast};
use std::ops::Range;

/// How many imports of a block can go by each other. Some of them do so in a ring.
const MOST_STEPS: usize = 6;

impl Walker<'_> {
    /// The items of a block are there for all of it, a variable from its statement on.
    pub(super) fn block(&mut self, list: &ast::StmtList) {
        let mut imports = Vec::new();
        for item in list.syntax().children().filter_map(ast::Item::cast) {
            if let ast::Item::Use(it) = item {
                imports.push(it);
                continue;
            }
            let name = item.syntax().children().find_map(ast::Name::cast);
            if let Some(name) = name {
                self.declare(name.text().to_string(), kinds(&item));
            }
        }
        self.brought(&imports, range(list.syntax()));
        self.inside(list.syntax());
    }

    /// The names that the imports bring their block.
    fn brought(&mut self, imports: &[ast::Use], block: Range<usize>) {
        let mut all: Vec<Leaf> = Vec::new();
        // The end of the statement of each, and what it is there for.
        let mut statements: Vec<(usize, Vec<String>)> = Vec::new();
        for import in imports {
            let end = range(import.syntax()).end;
            let own = attributes(import);
            let own: Vec<String> = conditions(&own).cloned().collect();
            for leaf in import.use_tree().map_or(Vec::new(), |it| leaves(&it)) {
                all.push(leaf);
                statements.push((end, own.clone()));
            }
        }
        // One can go by what another one brings: `use crate::a; use a::take;`.
        for _ in 0..MOST_STEPS {
            let steps: Vec<_> = (0..all.len()).map(|at| self.step(&all, at)).collect();
            if steps.iter().all(Option::is_none) {
                break;
            }
            for (leaf, step) in all.iter_mut().zip(steps) {
                if let Some((path, is_global)) = step {
                    leaf.parts.splice(..1, path);
                    leaf.is_global = is_global;
                }
            }
        }
        for (leaf, (end, own)) in all.into_iter().zip(statements) {
            self.found.inner.push(Inner {
                parts: leaf.parts.clone(),
                is_global: leaf.is_global,
                star: leaf.local.is_none().then_some(self.found.stars.len()),
                local: leaf.local.clone(),
                span: self.at(leaf.span.start)..self.at(leaf.span.end),
                block: self.at(block.start)..self.at(block.end),
                conditions: self.conditions.clone(),
            });
            match leaf.local {
                Some(name) => self.locals.push(Local {
                    name,
                    kinds: u8::MAX,
                    import: Some((leaf.parts, leaf.is_global)),
                }),
                None => {
                    self.stars.push(self.found.stars.len());
                    self.found.stars.push(Star {
                        parts: leaf.parts,
                        is_global: leaf.is_global,
                        end: self.at(end),
                        conditions: self.conditions.clone(),
                        own,
                    });
                }
            }
        }
    }

    /// The path of the import that brings the first name of the one at `index`, in its block or in one
    /// around that.
    fn step(&self, all: &[Leaf], index: usize) -> Option<(Vec<String>, bool)> {
        let leaf = &all[index];
        let first = leaf.parts.first()?.as_str();
        if leaf.is_global || matches!(first, "crate" | "self" | "super") {
            return None;
        }
        let mut others = all.iter().enumerate();
        let by = others.find(|(at, it)| {
            *at != index && it.local.as_deref() == Some(first) && it.parts != [first]
        });
        if let Some((_, it)) = by {
            return Some((it.parts.clone(), it.is_global));
        }
        self.local(first, TYPE, None)?.import.clone()
    }
}
