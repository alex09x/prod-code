/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! The new file with the item in it and the imports that it needs.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::PathBuf;

use anyhow::{Result, ensure};

use super::files::module_path;
use super::follow::forget;
use super::item::{Need, with_comments};
use super::known::is_builtin;
use super::linked::assigned;
use super::module::{Entry, Import, Module, Place};
use super::origin::Origin;
use super::place::{Wanted, blank_lines, place_of_a_block, with_import};
use super::read::{Node, field, read, span, statements};
use super::rewrite::Planner;
use super::steps::{is_endless, is_for_main};
use super::view::View;
use crate::move_polyglot::edits::{line_end, newline};

impl Planner<'_> {
    pub fn new_file(&mut self, text: Option<&str>, around: &[PathBuf]) -> Result<String> {
        let (route, item) = (self.route, self.route.item);
        let to = self.called(route.new);
        let was = text.unwrap_or_default();
        self.tell_ties(was);
        self.tell_covered(was);
        self.tell_own_names();
        let mut out = forget(was, route, self.before, &to)?;
        let module = read(&out, Module::of);
        ensure!(
            !module.binds(&item.name),
            "{to} already declares `{}`",
            item.name
        );
        let is_new = was.trim().is_empty();
        let is_late = self.module.has_late_types && item.is_typed && !module.has_late_types;
        if is_late && is_new {
            out = "from __future__ import annotations\n".to_string();
        }
        // The line would change the types of the classes that the file has already.
        self.has_quotes = is_late && !is_new;
        let mut wanting: Vec<(String, Need)> = item
            .needs
            .iter()
            .map(|(name, need)| (name.clone(), *need))
            .collect();
        // In the order in which they stand in the old file.
        wanting.sort_by_key(|(name, _)| {
            let imports = self.module.import_of(name);
            imports
                .first()
                .map(|(it, entry)| (it.span.start, entry.span.start))
        });
        wanting.reverse();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut brought: Vec<Range<usize>> = Vec::new();
        let mut missing = Vec::new();
        while let Some((name, need)) = wanting.pop() {
            let is_there = self.is_new_module(&name) || self.name_there(&name).is_some();
            if !seen.insert(name.clone()) || is_there {
                continue;
            }
            let texts = [(route.new.to_path_buf(), out.clone())].into();
            let now = View::new(route.files, texts);
            let (imports, block) = match self.source_of(&name) {
                Origin::Nothing => {
                    self.compare_builtin(&now, &name);
                    continue;
                }
                Origin::Own if now.has(route.new, &name) => {
                    self.compare(&now, &name);
                    continue;
                }
                Origin::Own => {
                    missing.push((name, need));
                    continue;
                }
                Origin::Import(entries) => (entries, None),
                Origin::Block(block) => (Vec::new(), Some(block)),
                Origin::Both(entries, block) => (entries, Some(block)),
            };
            for (import, entry) in imports {
                out = self.with_need(&out, &now, &name, (&import, &entry));
            }
            let Some(block) = block.filter(|it| !brought.contains(it)) else {
                continue;
            };
            if now.has(route.new, &name) {
                self.compare(&now, &name);
                continue;
            }
            out = with_block(&out, &self.code_at(&block));
            self.notes
                .push(format!("{to}: takes along how `{name}` is made"));
            let uses = self.module.uses.iter();
            let inside = uses.filter(|it| block.contains(&it.span.start));
            wanting.extend(inside.map(|it| (it.name.clone(), Need::Run)));
            brought.push(block);
        }
        out = self.with_old(out, missing, around);
        let was_there = !self
            .before
            .module(route.new)
            .import_of(&item.name)
            .is_empty();
        out = self.placed(&out, was_there);
        if self.is_listed() {
            out = super::lists::with_shown(&out, &item.name);
        }
        // A new file ends its lines as the old one does.
        if is_new && newline(self.text) == "\r\n" {
            out = out.replace("\r\n", "\n").replace('\n', "\r\n");
        }
        Ok(out)
    }

    /// `text` of the new file with an import of the `names` that the old file has itself.
    fn with_old(
        &mut self,
        mut text: String,
        names: Vec<(String, Need)>,
        around: &[PathBuf],
    ) -> String {
        let (old, new) = (self.route.old, self.route.new);
        let (from, to) = (self.called(old), self.called(new));
        // Then the old file imports the item from the new one, and neither can be loaded first.
        let is_circle = self.route.is_kept;
        let in_circle = names
            .iter()
            .filter(|(_, need)| is_circle && *need == Need::Run);
        let in_circle: Vec<String> = in_circle.map(|(name, _)| format!("`{name}`")).collect();
        if !in_circle.is_empty() {
            let names = in_circle.join(", ");
            self.problems.push(format!(
                "the item uses {names} of {from}, and {from} uses the item, so that each would \
                 import the other. Move {names} first"
            ));
        }
        let path = self.path_from(new, &module_path(old), around);
        for (name, need) in &names {
            if is_circle && *need == Need::Run {
                continue;
            }
            let mut steps = self
                .module
                .steps
                .iter()
                .filter(|it| it.binds.contains(name));
            if steps.next().is_some_and(|it| it.is_main) && steps.all(|it| it.is_main) {
                self.problems.push(format!(
                    "{from} has `{name}` only when it is the program, and the item needs it"
                ));
            }
            let places = read(self.text, |source| assigned(source, name));
            if let Some(at) = places.first() {
                let place = crate::signature::position_at(self.text, *at).unwrap_or_default();
                self.problems.push(format!(
                    "a function of {from} gives `{name}` another value, and the item would not see \
                     it ({from}:{}:{})",
                    place.0, place.1
                ));
            }
            if let Some(place) = self.assigned_by_others(name, around) {
                self.problems.push(format!(
                    "`{name}` of {from} gets another value from outside, and the item would not see it \
                     ({place})"
                ));
            }
            let wanted = Wanted {
                module: Some(&path),
                entry: name,
                is_type: is_circle,
                behind: "",
            };
            self.notes.push(format!("{to}: {}", wanted.statement()));
            text = self.with_import(&text, &wanted);
        }
        text
    }

    pub fn with_import(&self, text: &str, wanted: &Wanted) -> String {
        let files = self.route.files;
        with_import(text, wanted, &|name| files.is_own(name))
    }

    /// `text` of the new file with an import of `name` like the one that the old file has.
    fn with_need(
        &mut self,
        text: &str,
        now: &View,
        name: &str,
        (import, entry): (&Import, &Entry),
    ) -> String {
        let (files, old, new) = (self.route.files, self.route.old, self.route.new);
        let to = self.called(new);
        let module = now.module(new);
        let there = module.import_of(name);
        let is_plain = import.module.is_none();
        let is_type = import.place == Place::Types;
        let has_plain = there
            .iter()
            .any(|(it, there)| it.module.is_none() && there.name == entry.name);
        if now.has(new, name)
            && !(is_plain && !has_plain && there.iter().all(|(it, _)| it.module.is_none()))
        {
            // One for the annotations alone is not there when the code runs, and pydantic reads them
            // then.
            let is_silent = !there.is_empty()
                && !module.own.contains_key(name)
                && there.iter().all(|(it, _)| it.place == Place::Types);
            if !is_silent || is_type {
                self.compare(now, name);
                return text.to_string();
            }
        }
        // The new file uses the function of Python that this name would cover.
        let is_covered =
            is_builtin(name) && module.uses.iter().any(|it| it.name == name) && !now.has(new, name);
        if is_covered {
            self.problems.push(format!(
                "{to} uses the `{name}` of Python, and the item needs another one"
            ));
        }
        let found = match is_plain {
            true => files.find(old, &entry.name),
            false => files.find(old, &import.written),
        };
        let module = self.before.module_of(old, import, entry);
        let is_new = found.as_ref().and_then(|it| it.file()) == Some(new);
        if is_new || module.as_deref() == Some(module_path(new).as_path()) {
            let what = if is_new { &entry.name } else { &entry.local };
            if !is_new || entry.has_alias {
                self.problems
                    .push(format!("the item has another name for `{what}` of {to}"));
            }
            return text.to_string();
        }
        let path = found.filter(|_| !is_plain).map(|it| it.path());
        let path = path.or_else(|| files.relative_path(old, &import.written));
        let path = path.map(|it| files.named_like(new, &it, (old, &import.written)));
        let path = path.unwrap_or_else(|| import.written.clone());
        let entry = match entry.has_alias {
            true => format!("{} as {}", entry.name, entry.local),
            false => entry.name.clone(),
        };
        // `# type: ignore` is for this very import.
        let end = line_end(self.text, import.span.end);
        let behind = self.text[import.span.end.min(end)..end].trim();
        let is_for_types = behind.starts_with('#')
            && ["type: ignore", "pyright: ignore"]
                .iter()
                .any(|it| behind.contains(it));
        let wanted = Wanted {
            module: (!is_plain).then_some(path.as_str()),
            entry: &entry,
            is_type,
            behind: if is_for_types { behind } else { "" },
        };
        self.notes.push(format!("{to}: {}", wanted.statement()));
        self.with_import(text, &wanted)
    }

    /// Whether the item can only be made behind something that the new module has at `at` or below it.
    fn is_made_later(&self, module: &Module, at: usize) -> bool {
        let code = self.code_at(&self.route.item.lines);
        let head = match module.has_late_types {
            true => "from __future__ import annotations\n",
            false => "",
        };
        let own = read(&format!("{head}{code}"), Module::of);
        let mut needs = own.steps.iter().flat_map(|it| &it.needs);
        needs.any(|need| {
            let made = module
                .steps
                .iter()
                .filter(|it| it.binds.contains(&need.name));
            let imports = module.import_of(&need.name).into_iter();
            let imports = imports.map(|(it, _)| it.span.start);
            let first = made.map(|it| it.span.start).chain(imports).min();
            first.is_some_and(|it| it >= at)
        })
    }

    /// `text` of the new file with the item at its end, but in front of the code that needs it and
    /// of what runs when the file is the program. When the file had the item by an import
    /// (`was_there`), it is looked at more closely what of its code can come to it.
    fn placed(&self, text: &str, was_there: bool) -> String {
        let item = self.route.item;
        let nl = newline(if text.is_empty() { self.text } else { text });
        let lines = self.code_at(&item.lines);
        let lines = lines.replace("\r\n", "\n").trim_end().replace('\n', nl);
        let own = if item.is_block { 2 } else { 1 };
        let gap = |other: Option<&Node>| nl.repeat(other.map_or(own, blank_lines).max(own));
        read(text, |source| {
            let module = Module::of(source);
            let body = statements(source.root);
            let user = module.first_use(&item.name).or_else(|| {
                let step = module.first_reach(&item.name, was_there);
                step.filter(|it| !self.is_made_later(&module, it.span.start))
            });
            let user = user.and_then(|step| {
                body.iter()
                    .position(|it| span(*it).contains(&step.span.start))
            });
            let is_program =
                |it: &Node| is_for_main(source, field(*it, "condition")) || is_endless(source, *it);
            let next = user.or_else(|| body.iter().position(is_program));
            let Some(next) = next else {
                return match text.trim_end() {
                    "" => format!("{lines}{nl}"),
                    above => format!("{above}{nl}{}{lines}{nl}", gap(body.last())),
                };
            };
            let at = with_comments(source, body[next].start_byte());
            let above = text[..at].trim_end();
            let above = match above {
                "" => String::new(),
                above => format!(
                    "{above}{nl}{}",
                    gap(next.checked_sub(1).map(|it| &body[it]))
                ),
            };
            format!(
                "{above}{lines}{nl}{}{}",
                gap(Some(&body[next])),
                &text[at..]
            )
        })
    }
}

/// `text` with a statement of several lines behind the imports at its top.
fn with_block(text: &str, block: &str) -> String {
    let block = block.replace("\r\n", "\n").replace('\n', newline(text));
    let (at, added) = read(text, |source| place_of_a_block(source, block.trim_end()));
    format!("{}{added}{}", &text[..at], &text[at..])
}
