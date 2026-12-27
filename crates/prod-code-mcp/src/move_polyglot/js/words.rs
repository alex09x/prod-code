/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! The words at the top of a file that tell a compiler or a framework how to take it: `"use client";`
//! and `/** @jsx h */`.

use std::collections::BTreeSet;
use std::path::Path;

use super::files::folder;
use super::read::{range, read};
use super::rewrite::Planner;
use crate::move_polyglot::edits::text_in;

/// The comments that hold for a whole file.
const FOR_ALL: [&str; 4] = ["@jsx", "@ts-check", "@ts-nocheck", "@flow"];

struct Words {
    /// `"use client"`, with its quotes.
    directives: Vec<String>,
    /// `/** @jsx h */`.
    comments: Vec<String>,
}

fn words_of(text: &str, file: &Path) -> Words {
    let found = read(text, file, |source| {
        let text = source.program.source_text;
        let comments = source
            .program
            .comments
            .iter()
            .map(|it| &text[range(it.span)]);
        let comments = comments.filter(|it| FOR_ALL.iter().any(|word| it.contains(word)));
        let directives = source.program.directives.iter();
        Words {
            directives: directives
                .map(|it| text[range(it.span)].to_string())
                .collect(),
            comments: comments.map(String::from).collect(),
        }
    });
    found.unwrap_or(Words {
        directives: Vec::new(),
        comments: Vec::new(),
    })
}

impl Words {
    fn has(&self, directive: &str) -> bool {
        self.directives.iter().any(|it| it.contains(directive))
    }

    fn of_markup(&self) -> BTreeSet<&str> {
        let comments = self.comments.iter().map(String::as_str);
        comments.filter(|it| it.contains("@jsx")).collect()
    }
}

impl Planner<'_> {
    /// What a new file starts with: the words of the old one that hold for the item too.
    pub fn words_at_top(&self) -> String {
        let item = self.route.item;
        let words = words_of(self.text, self.route.old);
        let comments = words.comments.iter();
        let comments = comments.filter(|it| item.has_markup || !it.contains("@jsx"));
        // With `"use server";` others can call from outside what a file exports, so that it goes
        // along only when they could before.
        let directives = words.directives.iter();
        let directives =
            directives.filter(|it| item.exported().is_some() || !it.contains("use server"));
        let lines = comments.chain(directives).map(|it| format!("{it}\n"));
        lines.collect()
    }

    /// Whether the compiler reads the types in the comments of `file`.
    pub fn has_checks(&self, file: &Path, text: &str) -> bool {
        self.route.files.settings(file).has_checks || text.contains("@ts-check")
    }

    /// Says what the words in `text` of the new file make another thing of the item.
    pub fn compare_words(&mut self, text: &str, is_new: bool) {
        let (item, old, new) = (self.route.item, self.route.old, self.route.new);
        let (from, to) = (self.called(old), self.called(new));
        let is_shown = item.exported().is_some();
        if let Some(why) = closed(self.root, new, text) {
            let was_so = is_shown && closed(self.root, old, self.text) == Some(why);
            if !was_so && !item.is_default() {
                self.problems
                    .push(format!("{to} can have no more exports: {why}"));
            }
        }
        if is_new {
            return;
        }
        let (was, is) = (words_of(self.text, old), words_of(text, new));
        if item.has_markup && was.of_markup() != is.of_markup() {
            let words = was.of_markup().into_iter().chain(is.of_markup());
            let words = words.map(|it| format!("`{it}`")).collect::<Vec<_>>();
            self.problems.push(format!(
                "{from} and {to} do not make the same of markup: {}",
                words.join(", ")
            ));
        }
        if was.has("use server") && is_shown && !is.has("use server") {
            self.problems.push(format!(
                "`{}` can be called from outside, and in {to} it could not: that has no \"use server\"",
                item.name
            ));
        }
        let is_client = [&was, &is].map(|it| it.has("use client"));
        if is_client[0] != is_client[1] && !item.is_type {
            let (one, other) = if is_client[0] {
                (&from, &to)
            } else {
                (&to, &from)
            };
            self.notes
                .push(format!("{one} has \"use client\", and {other} does not"));
        }
    }
}

/// Why `file` can have no exports but the ones that a framework knows.
pub(super) fn closed(root: &Path, file: &Path, text: &str) -> Option<&'static str> {
    if words_of(text, file).has("use server") {
        return Some("it has \"use server\", and others can call from outside all that it exports");
    }
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let stem = name.split('.').next().unwrap_or_default();
    if stem.starts_with('+') {
        return Some("it is a route of SvelteKit");
    }
    let is_route = ["page", "layout", "route"].contains(&stem);
    let folders = folder(file)
        .ancestors()
        .take_while(|it| it.starts_with(root));
    let folders: Vec<&Path> = folders.collect();
    if !is_route || !folders.iter().any(|it| it.ends_with("app")) {
        return None;
    }
    let has_next = |folder: &&Path| {
        text_in(&folder.join("package.json")).is_ok_and(|it| it.contains("\"next\""))
    };
    let is_next = folders.iter().any(has_next);
    is_next.then_some("it is a route of Next.js")
}
