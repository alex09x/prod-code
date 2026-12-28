/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The examples in documentation. Each one is a program of its own, which uses the crate from outside.

use super::methods::Calls;
use super::{Callers, Followed, Known, Texts, User};
use crate::move_item::needs::without_braces;
use crate::move_item::ownership::Owner;
use crate::move_item::types::ModulePath;
use crate::move_item::world::{Added, World};
use ra_ap_syntax::Edition;
use std::collections::BTreeSet;
use std::ops::Range;

/// What makes a program of the lines that have no `fn main`.
const MAIN: &str = "fn main() {\n";

/// A part of a text, and what stands there now.
pub(super) type Edit = (Range<usize>, String);

/// The kind of such a program.
pub(super) const KIND: &str = "example in documentation";

/// The code of an example as it stands in the file.
struct Code {
    /// The places of its lines, and where one has the sign `#` that hides it.
    lines: Vec<(Range<usize>, Option<usize>)>,
    text: String,
    /// The number of lines in front that the file does not have.
    added: usize,
}

impl Code {
    fn of(text: &str, lines: &[Range<usize>]) -> Self {
        let lines = lines.iter().map(|it| {
            let line = &text[it.clone()];
            let own = line.trim_start();
            let is_hidden = own == "#" || own.starts_with("# ") || own.starts_with("##");
            (it.clone(), is_hidden.then(|| line.len() - own.len()))
        });
        let lines: Vec<(Range<usize>, Option<usize>)> = lines.collect();
        let plain = lines.iter().map(|(span, sign)| {
            let mut line = text[span.clone()].to_string();
            if let Some(at) = sign {
                line.replace_range(*at..*at + 1, " ");
            }
            line
        });
        let plain = plain.collect::<Vec<_>>().join("\n");
        match plain.contains("fn main") {
            true => Self {
                lines,
                text: plain,
                added: 0,
            },
            false => Self {
                lines,
                text: format!("{MAIN}{plain}\n}}"),
                added: 1,
            },
        }
    }

    /// The part of the file `text` that the example is, and what it becomes with the lines of `changed`.
    fn written(&self, changed: &str, text: &str) -> Option<Edit> {
        let old: Vec<&str> = self.text.lines().collect();
        let new: Vec<&str> = changed.lines().collect();
        let old = old.get(self.added..old.len().checked_sub(self.added)?)?;
        let new = new.get(self.added..new.len().checked_sub(self.added)?)?;
        let (first, last) = (&self.lines.first()?.0, &self.lines.last()?.0);
        let line_start = |at: usize| text[..at].rfind('\n').map_or(0, |it| it + 1);
        // `"]` behind the text of an attribute
        let tail = |at: usize| text[at..].split('\n').next().unwrap_or_default().trim_end();
        let others = &self.lines[..self.lines.len() - 1];
        let is_plain = others.iter().all(|(it, _)| tail(it.end).is_empty());
        // Something else can stand between them, such as `#[inline]`.
        let mut between = self
            .lines
            .windows(2)
            .map(|it| &text[it[0].0.end..it[1].0.start]);
        let is_whole = between.all(|it| it.matches('\n').count() == 1);
        if !is_whole || !(is_plain || old.len() == new.len()) {
            return None;
        }
        let ending = match text[first.start..].contains("\r\n") {
            true => "\r\n",
            false => "\n",
        };
        let mut lines: Vec<String> = Vec::new();
        for change in similar::capture_diff_slices(similar::Algorithm::Myers, old, new) {
            let (from, to) = (change.old_range(), change.new_range());
            for (index, line) in new[to].iter().enumerate() {
                // A new line is like the one in its place, or like the one above it.
                let near = match from.is_empty() {
                    true => from.start.saturating_sub(1),
                    false => (from.start + index).min(from.end - 1),
                };
                let (span, hidden) = self.lines.get(near)?;
                let mut line = line.to_string();
                let is_blank = |at: usize| line.as_bytes().get(at) == Some(&b' ');
                if let Some(at) = hidden.filter(|it| is_blank(*it)) {
                    line.replace_range(at..at + 1, "#");
                }
                // With what stands in front of the text: `    ///`.
                let sign = &text[line_start(span.start)..span.start];
                let tail = if span == last { "" } else { tail(span.end) };
                lines.push(format!("{sign}{}{tail}", line.trim_end()));
            }
        }
        Some((line_start(first.start)..last.end, lines.join(ending)))
    }
}

impl Callers<'_> {
    /// What to write in the `text` of the file `owner` for the `examples` in its documentation to go on
    /// having the item, and whether one of them cannot.
    pub(super) fn examples(
        &self,
        owner: &Owner,
        examples: &[Vec<Range<usize>>],
        (texts, calls): (&Texts, &Calls),
        text: &str,
    ) -> (Vec<Edit>, bool) {
        let codes: Vec<Code> = examples.iter().map(|it| Code::of(text, it)).collect();
        let programs = codes.iter().enumerate().map(|(index, code)| {
            let name = format!("example {index}");
            let mut own = owner.clone();
            own.identity = format!("{}: {KIND}", owner.manifest.display());
            own.kind = KIND;
            own.file = owner.file.join(&name);
            own.module = ModulePath {
                krate: "example".to_string(),
                segments: vec![name],
            };
            own.scope = 0..code.text.len();
            own.declaration = None;
            Added {
                owner: own,
                visibility: None,
                conditions: Vec::new(),
            }
        });
        let programs: Vec<Added> = programs.collect();
        let sources = programs.iter().zip(&codes);
        let sources = sources.map(|(it, code)| (it.owner.file.clone(), code.text.clone()));
        let sources: Texts = sources.collect();
        let added: Vec<Added> = self.added.iter().chain(&programs).cloned().collect();
        let callers = Callers {
            before: World::new(self.graph, sources.clone(), &programs),
            added: &added,
            known: Known::default(),
            macros: Default::default(),
            ..*self
        };
        let mut all = texts.clone();
        all.extend(sources);
        let mut done = Followed::default();
        let mut edits = Vec::new();
        for (program, code) in programs.iter().zip(&codes) {
            let owners = vec![program.owner.clone()];
            let user = User {
                file: program.owner.file.clone(),
                path: callers.path_in_example(&owners, owner),
                owners,
            };
            for is_last in [false, true] {
                callers.rewrite(&user, &mut all, is_last);
            }
            callers.import((&user, false), &mut all, &mut BTreeSet::new(), &mut done);
            callers.methods_of(&user, calls, &mut all, &mut done);
            if callers.rewrite(&user, &mut all, true) {
                done.problems.push(String::new());
            }
            let changed = without_braces(&all[&user.file], &code.text, owner.edition);
            if changed != code.text {
                edits.extend(code.written(&changed, text));
            }
        }
        (edits, !done.problems.is_empty())
    }

    /// What an example of the file `owner` calls the item in its new place.
    fn path_in_example(&self, example: &[Owner], owner: &Owner) -> Option<String> {
        let home = self.homes(self.to).into_iter().next()?;
        if owner.identity != home.identity {
            return self.path_for(example);
        }
        let start = match owner.edition {
            // The name of a crate is no name of a module there.
            Edition::Edition2015 => "::",
            _ => "",
        };
        let module = home.module.segments.iter().map(|it| format!("::{it}"));
        let module: String = module.collect();
        Some(format!(
            "{start}{}{module}::{}",
            home.module.krate, self.name
        ))
    }
}

/// Whether the file is one that `cargo test` takes examples from.
pub(super) fn has_examples(owner: &Owner) -> bool {
    owner.kind == "lib"
}
