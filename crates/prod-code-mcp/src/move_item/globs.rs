/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `pub use a::*` shows what is in `a`. It is no use of an item there, so nothing tells that the
//! item is no longer shown when it moves.

mod scopes;
mod sources;

use super::imports::add_import;
use super::ownership::{Graph, Owner};
use super::rust_syntax::{self, line_start};
use ra_ap_syntax::{AstNode, ast};
use scopes::{Scope, Use, attributes, is_condition, kinds};
pub(super) use sources::Kept;
use sources::{Place, Source, Taken, conditions, is_public};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::PathBuf;

/// An item that moves between two modules, and that others can name.
pub(super) struct Moved<'m> {
    graph: &'m Graph,
    from: &'m [Owner],
    to: &'m [Owner],
    name: &'m str,
    /// `pub`, or `pub(crate)`.
    visibility: String,
    /// Those of its names.
    kinds: u8,
    /// `#[cfg(unix)]` in front of it.
    conditions: Vec<String>,
}

#[derive(Debug, Default, PartialEq)]
pub(super) struct Followed {
    /// The lines that show the item again, with their files.
    pub added: Vec<(PathBuf, String)>,
    /// The files that showed it and cannot name its new place.
    pub lost: Vec<PathBuf>,
}

impl<'m> Moved<'m> {
    /// The item that is declared at `line` of the `text` of its old file. `None` when only that file
    /// can name it.
    pub fn new(
        graph: &'m Graph,
        (from, to): (&'m [Owner], &'m [Owner]),
        name: &'m str,
        (text, line): (&str, u32),
    ) -> Option<Self> {
        let edition = rust_syntax::edition(&from[0].root);
        let visibility = rust_syntax::visibility(text, line, edition)?;
        let item = ast::Item::cast(rust_syntax::item_at(text, line, edition)?)?;
        let mut conditions = attributes(&item);
        conditions.retain(|it| is_condition(it));
        Some(Self {
            graph,
            from,
            to,
            name,
            visibility,
            kinds: kinds(&item),
            conditions,
        })
    }

    /// Adds a line for the item to the modules that showed it by a star, in `texts`, which has the
    /// files that the move changes. When others still have it `by_old`, the module that it leaves
    /// gets that line, and shows it to all of them. So it does where nobody can tell what a line beside
    /// the star would change.
    pub fn follow(&self, texts: &mut BTreeMap<PathBuf, String>, mut by_old: bool) -> Followed {
        let mut done = Followed::default();
        let sources = self.sources(texts);
        let mut wanting: Vec<(Place, &Use)> = Vec::new();
        let has_twin = self.has_twin();
        // No other crate has one that is not `pub`, and in this one all who use it are known.
        for source in sources.iter().filter(|_| self.visibility == "pub") {
            for scope in &source.scopes {
                let place = (source, scope);
                let stars = scope.uses.iter().filter(|it| it.local.is_none());
                for star in stars.filter(|it| is_public(it)) {
                    if !self.leads_to_old(&sources, source, &star.path, 0) {
                        continue;
                    }
                    let conditions: Vec<&String> = conditions(&star.attributes).collect();
                    let taken = self.taken(&sources, place, &conditions);
                    if taken == Taken::Surely
                        || self.was_hidden(place, &conditions)
                        || self.shows(&sources, place, &conditions, &mut Vec::new())
                    {
                        continue;
                    }
                    // By another name of the module the star can bring another one in other builds.
                    let is_plain = star.path.is(&source.from) && !has_twin;
                    by_old |= taken == Taken::Perhaps || !is_plain;
                    wanting.push((place, star));
                }
            }
        }
        let mut hidden = wanting
            .iter()
            .filter(|((it, scope), _)| !self.can_name(it, &scope.module));
        if by_old || hidden.next().is_some() {
            let old = self.old(&sources);
            // `pub use child::*;` is there from the last move.
            let scope = old.and_then(|it| Some((it, it.scopes.first()?)));
            if scope.is_some_and(|it| self.shows(&sources, it, &[], &mut Vec::new())) {
                return done;
            }
            let line = old.and_then(|it| Some((it, self.shown_by_old(it)?)));
            match line {
                Some((source, (text, line))) => {
                    texts.insert(source.file.clone(), text);
                    done.added.push((source.file.clone(), line));
                }
                None => {
                    let files = wanting.iter().map(|((it, _), _)| it.file.clone());
                    done.lost = files.collect::<BTreeSet<_>>().into_iter().collect();
                }
            }
            return done;
        }
        let mut edits: BTreeMap<&PathBuf, Vec<(Range<usize>, String)>> = BTreeMap::new();
        for ((source, scope), star) in wanting {
            let (line, changes) = self.line((source, scope), star);
            edits.entry(&source.file).or_default().extend(changes);
            done.added.push((source.file.clone(), line));
        }
        for (file, mut edits) in edits {
            let source = sources.iter().find(|it| it.file == *file);
            let mut text = source.map(|it| it.text.clone()).unwrap_or_default();
            edits.sort_by_key(|(range, _)| (range.start, range.end));
            for (range, by) in edits.into_iter().rev() {
                text.replace_range(range, &by);
            }
            texts.insert(file.clone(), text);
        }
        done
    }

    /// The import of the item that the module has for itself.
    fn own<'s>(&self, source: &Source, scope: &'s Scope) -> Option<&'s Use> {
        let mut uses = scope.uses.iter();
        uses.find(|it| it.local.as_deref() == Some(self.name) && it.path.is(&self.new_path(source)))
    }

    /// The text of the old file with the item shown to all who show that module.
    fn shown_by_old(&self, source: &Source) -> Option<(String, String)> {
        let module = &self.from[0].module.segments;
        let scope = source.scopes.first().filter(|it| it.module == *module)?;
        let line = format!("{} use {};", self.visibility, self.new_path(source));
        let newline = if source.text.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        // Without its feature the item is not there.
        let conditions = |there: &[String]| -> String {
            let new = self.conditions.iter().filter(|it| !there.contains(it));
            new.map(|it| format!("{it}{newline}")).collect()
        };
        let Some(own) = self.own(source, scope) else {
            let whole = format!("{}{line}", conditions(&[]));
            let text = source.text.trim_start_matches(['\r', '\n']);
            let mut text = add_import(text, &whole);
            // A blank line stands between the only import and the first item.
            let end = text.find(&whole).map_or(0, |it| it + whole.len());
            let behind = &text[end..];
            if scope.uses.is_empty()
                && !behind.trim().is_empty()
                && !behind.starts_with(&newline.repeat(2))
            {
                text.insert_str(end, newline);
            }
            return Some((text, line));
        };
        let mut text = source.text.clone();
        let visibility = format!("{} ", self.visibility);
        text.replace_range(own.visibility_at..own.word, &visibility);
        text.insert_str(own.visibility_at, &conditions(&own.attributes));
        own.is_alone.then_some((text, line))
    }

    /// The line for the item beside `star`, and what to write for it.
    fn line(&self, (source, scope): Place, star: &Use) -> (String, Vec<(Range<usize>, String)>) {
        let text = &source.text;
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let indent = |at: usize| {
            let indent = &text[line_start(text, at)..at];
            if indent.trim().is_empty() { indent } else { "" }
        };
        let mut attributes = star.attributes.clone();
        let own = self.conditions.iter().filter(|it| !attributes.contains(it));
        let own: Vec<String> = own.cloned().collect();
        attributes.extend(own);
        let line = format!("pub use {};", self.new_path(source));
        let mut changes = Vec::new();
        if let Some(own) = self.own(source, scope).filter(|it| it.is_alone) {
            let inside = |it: &String| {
                let inside = it.split_once('(')?.1;
                Some(inside.rsplit_once(')')?.0.trim().to_string())
            };
            let mut others = conditions(&attributes).filter(|it| !own.attributes.contains(it));
            let others: Option<Vec<String>> = others.by_ref().map(inside).collect();
            match others.unwrap_or_default().as_slice() {
                [] => {
                    changes.push((own.visibility_at..own.word, "pub ".to_string()));
                    return (line, changes);
                }
                // The import for itself stays where the star is not.
                others => {
                    let others = match others {
                        [one] => one.clone(),
                        more => format!("all({})", more.join(", ")),
                    };
                    let start = own.span.start;
                    let not = format!("#[cfg(not({others}))]{newline}{}", indent(start));
                    changes.push((start..start, not));
                }
            }
        }
        let end = star.span.end;
        // `pub mod prelude { pub use crate::a::*; }`
        if !text[line_start(text, star.span.start)..star.span.start]
            .trim()
            .is_empty()
        {
            attributes.push(line.clone());
            changes.push((end..end, format!(" {}", attributes.join(" "))));
            return (line, changes);
        }
        let indent = indent(star.span.start);
        let rest = text[end..].split(['\r', '\n']).next().unwrap_or_default();
        let has_comment = rest.trim().is_empty() || rest.trim().starts_with("//");
        let at = if has_comment { end + rest.len() } else { end };
        attributes.push(line.clone());
        let lines = attributes.iter().map(|it| format!("{newline}{indent}{it}"));
        changes.push((at..at, lines.collect()));
        (line, changes)
    }
}

#[cfg(test)]
#[path = "globs/tests.rs"]
mod tests;
