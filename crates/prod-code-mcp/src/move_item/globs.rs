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

mod sources;

use super::needs::{Line, negated, with_lines_in};
use super::ownership::{Graph, Owner};
use super::rust_syntax::{self, exclude, line_start, without_implied};
use super::world::{Added, MACRO, Place, Use, World, attributes, is_condition, kinds};
use ra_ap_syntax::{AstNode, ast};
use sources::{Source, Taken, conditions};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::PathBuf;

/// An item that moves between two modules, and that others can name.
pub(super) struct Moved<'m> {
    graph: &'m Graph,
    from: &'m [Owner],
    to: &'m [Owner],
    name: &'m str,
    /// `pub`, or `pub(crate)`. Nothing for one that is private to its module and to those below.
    visibility: String,
    /// Those of its names.
    kinds: u8,
    is_module: bool,
    /// `#[cfg(unix)]` in front of it.
    conditions: Vec<String>,
    /// The module that it goes to, when that is new.
    added: &'m [Added],
    /// The crates after the move, when files go along.
    after: &'m Graph,
}

#[derive(Debug, Default, PartialEq)]
pub(super) struct Followed {
    /// The lines that show the item again, with their files.
    pub added: Vec<(PathBuf, String)>,
    /// The files that showed it and cannot name its new place.
    pub lost: Vec<PathBuf>,
}

impl<'m> Moved<'m> {
    /// The item that is declared at `line` of the `text` of its old file. `None` for a private one, but
    /// for that which has another beside it for the other builds: whoever names both goes on doing so.
    #[cfg(test)]
    pub fn new(
        graph: &'m Graph,
        (from, to): (&'m [Owner], &'m [Owner]),
        name: &'m str,
        (text, line): (&str, u32),
    ) -> Option<Self> {
        Self::with(graph, (from, to), name, (text, line), (&[], &[]))
    }

    /// The same for an item that gets these conditions from its old module, and goes to a module that
    /// is `added`.
    pub fn with(
        graph: &'m Graph,
        (from, to): (&'m [Owner], &'m [Owner]),
        name: &'m str,
        (text, line): (&str, u32),
        (more, added): (&[String], &'m [Added]),
    ) -> Option<Self> {
        let edition = from[0].edition;
        let node = rust_syntax::item_at(text, line, Some(name), edition)?;
        let visibility = rust_syntax::visibility(&node);
        let item = ast::Item::cast(node)?;
        let is_split = || {
            let world = World::new(graph, BTreeMap::new(), &[]);
            kinds(&item) != MACRO && world.has_other(&from[0], name, kinds(&item))
        };
        let visibility = visibility.or_else(|| is_split().then(String::new))?;
        let mut conditions = attributes(&item);
        conditions.retain(|it| is_condition(it));
        let more = more.iter().filter(|it| !conditions.contains(it)).cloned();
        let more: Vec<String> = more.collect();
        conditions.extend(more);
        Some(Self {
            graph,
            from,
            to,
            name,
            visibility,
            kinds: kinds(&item),
            is_module: matches!(item, ast::Item::Module(_)),
            conditions,
            added,
            after: graph,
        })
    }

    /// The same for a move after which the crates have the files of this graph.
    pub fn along(self, after: &'m Graph) -> Self {
        Self { after, ..self }
    }

    /// Whether more than the old module and those below can name it.
    pub fn is_open(&self) -> bool {
        !self.visibility.is_empty()
    }

    /// Whether other crates can name it, as far as its own visibility goes.
    pub fn is_public(&self) -> bool {
        self.visibility == "pub"
    }

    /// Adds a line for the item to the modules that showed it by a star, in `texts`, which has the
    /// files that the move changes. When others still have it `by_old`, the module that it leaves
    /// gets that line, and shows it to all of them. So it does where nobody can tell what a line beside
    /// the star would change.
    pub fn follow(&self, texts: &mut BTreeMap<PathBuf, String>, mut by_old: bool) -> Followed {
        let mut done = Followed::default();
        // No other crate has one that is not `pub`, and in this one all who use it are known.
        let sources = match self.is_public() {
            true => self.sources(&World::new(self.after, texts.clone(), self.added)),
            false => Vec::new(),
        };
        let world = World::new(self.after, texts.clone(), self.added);
        let before = World::new(self.graph, BTreeMap::new(), &[]);
        let mut wanting: Vec<(&Source, &Place, &Use)> = Vec::new();
        let old = &self.from[0];
        let has_twin = world.has_twin(old) || before.has_other(old, self.name, self.kinds);
        for source in &sources {
            for place in &source.places {
                let stars = place.scope().uses.iter().filter(|it| it.local.is_none());
                for star in stars.filter(|it| it.is_public()) {
                    if !self.leads_to_old(&world, place, star) {
                        continue;
                    }
                    let conditions: Vec<&String> = conditions(&star.attributes).collect();
                    let taken = self.taken(&world, (source, place), &conditions);
                    if taken == Taken::Surely
                        || self.was_hidden(&before, place, &conditions)
                        || self.shows(&world, place, &conditions)
                    {
                        continue;
                    }
                    // By another name of the module the star can bring another one in other builds.
                    let is_plain = star.path.is(&source.from) && !has_twin;
                    by_old |= taken == Taken::Perhaps || !is_plain;
                    wanting.push((source, place, star));
                }
            }
        }
        let mut hidden = wanting.iter().filter(|it| !self.can_name(&world, it.1));
        if by_old || hidden.next().is_some() {
            let old = self.old(&world);
            // `pub use child::*;` is there from the last move.
            if old
                .as_ref()
                .is_some_and(|it| self.shows(&world, &it.1, &[]))
            {
                return done;
            }
            let line = old.and_then(|(source, place)| {
                let here = world.conditions_of(&place);
                let line = self.shown_by_old((&source, &place), &here)?;
                Some((source.file, line))
            });
            match line {
                Some((file, (text, line))) => {
                    texts.insert(file.clone(), text);
                    done.added.push((file, line));
                }
                None => {
                    let files = wanting.iter().map(|it| it.0.file.clone());
                    done.lost = files.collect::<BTreeSet<_>>().into_iter().collect();
                }
            }
            return done;
        }
        let mut edits: BTreeMap<&PathBuf, Vec<(Range<usize>, String)>> = BTreeMap::new();
        for (source, place, star) in wanting {
            let (line, changes) = self.line((source, place), star);
            edits.entry(&source.file).or_default().extend(changes);
            done.added.push((source.file.clone(), line));
        }
        for (file, mut edits) in edits {
            let mut text = world.text(file).as_deref().unwrap_or_default().to_string();
            edits.sort_by_key(|(range, _)| (range.start, range.end));
            for (range, by) in edits.into_iter().rev() {
                text.replace_range(range, &by);
            }
            texts.insert(file.clone(), text);
        }
        done
    }

    /// The import of the item that the module has for itself.
    fn own<'p>(&self, source: &Source, place: &'p Place) -> Option<&'p Use> {
        let mut uses = place.scope().uses.iter();
        uses.find(|it| it.local.as_deref() == Some(self.name) && it.path.is(&self.new_path(source)))
    }

    /// The text of the old file with the item shown to all who show that module, which is there under
    /// the conditions `here`.
    fn shown_by_old(
        &self,
        (source, place): (&Source, &Place),
        here: &[String],
    ) -> Option<(String, String)> {
        let more = without_implied(self.conditions.clone(), here);
        let text: &str = &place.file.text;
        let visibility = match self.visibility.as_str() {
            "" => String::new(),
            own => format!("{own} "),
        };
        let line = format!("{visibility}use {};", self.new_path(source));
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
        // Without its feature the item is not there.
        let conditions = |there: &[String]| -> String {
            let new = more.iter().filter(|it| !there.contains(it));
            new.map(|it| format!("{it}{newline}")).collect()
        };
        let own = self.own(source, place);
        let known: Vec<String> = own.map_or(Vec::new(), |it| {
            self::conditions(&it.attributes).cloned().collect()
        });
        // `#[cfg(unix)] pub use b::open;` is there from the move of the other one.
        if let (Some(own), [one], [other]) = (own, known.as_slice(), more.as_slice())
            && (negated(one).as_ref() == Some(other) || negated(other).as_ref() == Some(one))
            && own.attributes.len() == 1
        {
            let mut text = text.to_string();
            text.replace_range(own.span.start..own.word, &visibility);
            return Some((text, line));
        }
        let own = own.filter(|_| !exclude(&known, &more));
        let Some(own) = own else {
            let (text, body) = match self.from[0].scope.start {
                0 => (text.trim_start_matches(['\r', '\n']), 0),
                _ => (text, place.scope().span.start),
            };
            let own = Line {
                conditions: more.clone(),
                text: line.clone(),
            };
            let text = with_lines_in(text, body, &[own], self.from[0].edition);
            return Some((text, line));
        };
        let mut text = text.to_string();
        text.replace_range(own.visibility_at..own.word, &visibility);
        text.insert_str(own.visibility_at, &conditions(&own.attributes));
        own.is_alone.then_some((text, line))
    }

    /// The line for the item beside `star`, and what to write for it.
    fn line(
        &self,
        (source, place): (&Source, &Place),
        star: &Use,
    ) -> (String, Vec<(Range<usize>, String)>) {
        let text = &place.file.text;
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
        if let Some(own) = self.own(source, place).filter(|it| it.is_alone) {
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
