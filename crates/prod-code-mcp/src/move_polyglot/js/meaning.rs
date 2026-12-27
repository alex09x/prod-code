/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! Whether the names that the item uses mean the same in its new file.

use std::path::Path;

use super::globals::{is_global, is_global_of, is_one_thing};
use super::item::used_in;
use super::module::Module;
use super::read::read;
use super::rewrite::Planner;
use crate::parameter_object::Language;

impl Planner<'_> {
    /// Says so when `was` of the new file calls another thing by the `name` that the item needs.
    pub fn compare(&mut self, was: &str, name: &str) {
        if self.is_same(name) || self.is_ambient(was, name) {
            return;
        }
        if self.is_alike(was, name) {
            let (item, old) = (self.route.item, self.route.old);
            let rest = read(self.text, old, |source| {
                used_in(source, |at| !item.has(at), &item.name)
            });
            let is_spare = !rest.unwrap_or_default().contains(name);
            self.notes.push(format!(
                "the item uses `{name}` of {}, which says the same as that of {}{}",
                self.called(self.route.new),
                self.called(old),
                if is_spare {
                    ", where nothing uses it now"
                } else {
                    ""
                }
            ));
            return;
        }
        self.other_one(name);
    }

    /// Whether both files have the same thing as `name`.
    pub fn is_same(&self, name: &str) -> bool {
        let (old, new) = (self.route.old, self.route.new);
        let (here, there) = (self.before.origin(old, name), self.before.origin(new, name));
        // `import React from "react"` and `import * as React from "react"`.
        let is_whole = |it: &str| ["default", "*"].contains(&it);
        match (&here, &there) {
            (Some((one, a)), Some((other, b))) => {
                let is_file = one.starts_with('/') || one.contains(":\\");
                let are_whole = !is_file && is_whole(a) && is_whole(b) && is_one_thing(one);
                one == other && (a == b || are_whole)
            }
            _ => here == there,
        }
    }

    fn other_one(&mut self, name: &str) {
        self.problems.push(format!(
            "`{name}` is another one in {} than in {}",
            self.called(self.route.new),
            self.called(self.route.old)
        ));
    }

    /// Whether something in one of the files goes by the name of a thing that the other one has without
    /// an import, `new Image()`.
    pub fn compare_unknown(&mut self, was: &str) {
        let (item, old, new) = (self.route.item, self.route.old, self.route.new);
        let module = read(was, new, Module::of).unwrap_or_default();
        let imported = module.imported(was);
        // `import process from "node:process"`
        let is_that = |file: &Path, name: &str| {
            let origin = self.before.origin(file, name);
            origin.is_some_and(|(module, entry)| is_global_of(&module, &entry, name))
        };
        let is_there = |it: &str| module.declared.contains_key(it) || imported.contains(it);
        // The compiler has seen every name of the old file, `VERSION` of a `.d.ts` too.
        let is_typed = Language::of(old) == Some(Language::TypeScript);
        let is_known = |it: &str| is_global(it) || (is_typed && module.declared.contains_key(it));
        let others = item.unknown.iter();
        let others = others.filter(|it| is_there(it) && is_known(it) && !is_that(new, it));
        let others: Vec<String> = others.cloned().collect();
        // What comes along can cover one that the new file uses.
        let brought = item.needs.iter();
        let brought = brought.filter(|it| !is_there(it) && !is_that(old, it));
        let covered = [&item.name].into_iter().chain(brought);
        let covered = covered.filter(|it| module.unknown.contains(*it) && is_global(it));
        let covered: Vec<String> = covered.cloned().collect();
        others.iter().for_each(|it| self.other_one(it));
        for name in covered {
            self.problems.push(format!(
                "{} uses another `{name}`, which no file declares",
                self.called(new)
            ));
        }
    }
}
