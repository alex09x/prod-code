/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! The new file with the item in it.

use std::ops::Range;
use std::path::PathBuf;

use anyhow::{Result, ensure};

use super::clause::{Clause, Entry, clauses, local_name};
use super::files::{folder, is_relative};
use super::follow::forget;
use super::item::starts_at;
use super::module::Module;
use super::place::{
    Kind, Wanted, attributes, below_header, take_out, with_comments, with_import, with_silent,
    word_above,
};
use super::read::{range, read};
use super::rewrite::{OF_MARKUP, Planner};
use super::steps::steps;
use crate::move_item::ownership::normalize;
use crate::move_polyglot::edits::{Edits, newline};
use crate::move_polyglot::specifiers::path_relative_from;

impl Planner<'_> {
    /// The new file with the item in it and the imports that it needs.
    pub fn new_file(&mut self, text: Option<&str>, around: &[PathBuf]) -> Result<String> {
        let (item, old, new) = (self.route.item, self.route.old, self.route.new);
        let to = self.called(new);
        let is_new = text.is_none_or(|it| it.trim().is_empty());
        let was = match text {
            Some(text) if !is_new => text.to_string(),
            _ => self.words_at_top(),
        };
        self.compare_words(&was, is_new);
        self.compare_unknown(&was);
        if let Some((at, what)) = &item.own_place
            && folder(old) != folder(new)
        {
            let place = crate::signature::position_at(self.text, *at).unwrap_or_default();
            let from = self.called(old);
            self.problems.push(format!(
                "the item asks for the place of its file by `{what}`, and it goes to another folder \
                 ({from}:{}:{})",
                place.0, place.1
            ));
        }
        let mut out = forget(&was, self.route, self.before, &to)?;
        let module = read(&out, new, Module::of).unwrap_or_default();
        let imported = module.imported(&out);
        let has = |name: &str| module.declared.contains_key(name) || imported.contains(name);
        ensure!(!has(&item.name), "{to} already declares `{}`", item.name);
        if let Some(name) = &item.export {
            ensure!(
                !module.shown.contains_key(name),
                "{to} already exports `{name}`"
            );
        }

        let own = read(self.text, old, |source| clauses(source.program));
        let own = own.unwrap_or_default();
        let mut missing = Vec::new();
        for name in self.needs(&own) {
            let is_silent = item.typed.contains(&name) || item.documented.contains(&name);
            if has(&name) {
                self.compare(&was, &name);
                // The new file has it only as a type.
                match without_type(&out, new, &name).filter(|_| !is_silent) {
                    Some(text) => out = text,
                    None => continue,
                }
            }
            let Some((clause, kind, entry)) = import_of(self.text, &own, &name) else {
                if !item.documented.contains(&name) || self.has_checks(new, &out) {
                    missing.push(name);
                }
                continue;
            };
            let other = self.route.files.find(old, &clause.module);
            if other.as_deref() == Some(new) {
                let problem = format!("the item has another name for `{name}` of {to}");
                self.problems.push(problem);
                continue;
            }
            let module = match other.filter(|_| !clause.module.contains('?')) {
                Some(other) => self.route.files.name(new, &other, &clause.module, &other),
                None => self.for_new_folder(&clause.module),
            };
            let above = word_above(self.text, clause.span.start);
            let wanted = Wanted {
                kind,
                entry,
                module: &module,
                is_type: clause.is_type,
                attributes: attributes(self.text, clause),
                above: above.map_or("", |it| self.text[it].trim()),
            };
            out = with_import(&out, new, &wanted);
            self.notes
                .push(format!("{to}: imports `{name}` from `{module}` too"));
        }
        for module in self.silent.clone() {
            let module = self.for_new_folder(&module);
            out = with_silent(&out, new, &module);
            self.notes.push(format!("{to}: imports `{module}` too"));
        }
        let out = self.with_old(out, missing, around);
        let out = self.placed(&out);
        // A new file ends its lines as the old one does.
        let has_returns = is_new && newline(self.text) == "\r\n";
        Ok(match has_returns {
            true => out.replace("\r\n", "\n").replace('\n', "\r\n"),
            false => out,
        })
    }

    /// The names that the item needs, in the order in which the old file imports them.
    fn needs(&self, own: &[Clause]) -> Vec<String> {
        let item = self.route.item;
        let mut needs: Vec<String> = item.needs.iter().cloned().collect();
        if item.has_markup {
            let more = OF_MARKUP.iter().filter(|it| !item.needs.contains(**it));
            let more = more.filter(|it| import_of(self.text, own, it).is_some());
            needs.extend(more.map(|it| it.to_string()));
        }
        let place = |name: &String| {
            let import = import_of(self.text, own, name);
            import.map(|(clause, _, entry)| (clause.span.start, self.text.find(entry)))
        };
        needs.sort_by_key(place);
        needs
    }

    /// `module`, when it is a relative path from the old file, as one from the new file.
    fn for_new_folder(&self, module: &str) -> String {
        let (old, new) = (folder(self.route.old), folder(self.route.new));
        if !is_relative(module) || old == new {
            return module.to_string();
        }
        let path = path_relative_from(&normalize(&old.join(module)), new);
        let path = path.to_string_lossy().replace('\\', "/");
        match path.starts_with("..") || path == "." {
            true => path,
            false => format!("./{path}"),
        }
    }

    /// The text of the old file at `lines`, with the exports that it needs and with its relative
    /// paths as ones from the new file.
    fn code_at(&self, lines: &Range<usize>) -> String {
        let item = self.route.item;
        let mut edits = Edits::default();
        for at in item.unexported.iter().filter(|it| lines.contains(*it)) {
            edits.replace(at - lines.start..at - lines.start, "export ");
        }
        for path in item.paths.iter().filter(|it| lines.contains(&it.start)) {
            let place = path.start - lines.start..path.end - lines.start;
            edits.replace(place, self.for_new_folder(&self.text[path.clone()]));
        }
        edits.apply(&self.text[lines.clone()])
    }

    /// `text` of the new file with the item at its end, or in front of the code that needs it while
    /// the file loads.
    fn placed(&self, text: &str) -> String {
        let item = self.route.item;
        let along = self.along.iter();
        let along = along.map(|(span, _)| self.text[span.clone()].to_string());
        let mut blocks: Vec<String> = along.chain([self.code_at(&item.lines)]).collect();
        if !item.parts.is_empty() {
            let parts = item.parts.iter().map(|it| self.code_at(it));
            blocks.push(parts.collect());
        }
        let blocks = blocks.iter().map(|it| it.replace("\r\n", "\n"));
        let blocks: Vec<String> = blocks.map(|it| it.trim_end().to_string()).collect();
        let newline = newline(if text.is_empty() { self.text } else { text });
        let lines = blocks.join("\n\n").replace('\n', newline);
        let first = read(text, self.route.new, |source| {
            let steps = steps(source, false);
            let index = steps
                .first_use(&item.name)
                .filter(|_| !item.is_function && !item.is_type)?;
            let body = &source.program.body;
            let above = index
                .checked_sub(1)
                .map_or(0, |it| range(oxc_span::GetSpan::span(&body[it])).end);
            let start = starts_at(&body[index]);
            let top = with_comments(text, source.program, start, above);
            Some(match index {
                0 => below_header(text, source.program, top, start),
                _ => top,
            })
        });
        if let Ok(Some(at)) = first {
            return format!("{}{lines}{newline}{newline}{}", &text[..at], &text[at..]);
        }
        match text.trim_end() {
            "" => format!("{lines}{newline}"),
            above => format!("{above}{newline}{newline}{lines}{newline}"),
        }
    }
}

/// The import of `text` that brings in `local`, with what it says for it.
fn import_of<'c>(
    text: &'c str,
    clauses: &'c [Clause],
    local: &str,
) -> Option<(&'c Clause, Kind, &'c str)> {
    clauses
        .iter()
        .filter(|it| !it.is_export)
        .find_map(|clause| {
            if let Some(entry) = clause.entries.iter().find(|it| it.other == local) {
                return Some((clause, Kind::Named, &text[entry.span.clone()]));
            }
            let is_it = |span: &Range<usize>| local_name(&text[span.clone()]) == local;
            let default = clause.default.clone().filter(is_it);
            let whole = clause.namespace.clone().filter(is_it);
            let default = default.map(|it| (clause, Kind::Default, &text[it]));
            default.or(whole.map(|it| (clause, Kind::Whole, &text[it])))
        })
}

/// `text` of `file` without `name` in an `import type`, when it has that.
fn without_type(text: &str, file: &std::path::Path, name: &str) -> Option<String> {
    let edits = read(text, file, |source| {
        let mut edits = Edits::default();
        for clause in clauses(source.program).iter().filter(|it| !it.is_export) {
            let is_it = |it: &Entry| it.other == name && (clause.is_type || it.is_type);
            let default = clause.default.clone().filter(|_| clause.is_type);
            let is_default = default.is_some_and(|it| &text[it] == name);
            if is_default || clause.entries.iter().any(is_it) {
                take_out(text, clause, is_it, is_default, &mut edits);
            }
        }
        edits
    });
    let edits = edits.ok().filter(|it| !it.is_empty())?;
    Some(edits.closed(text).apply(text))
}
