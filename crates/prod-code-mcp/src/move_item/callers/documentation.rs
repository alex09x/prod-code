/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The paths of an item in documentation: links, and what the examples write.

use super::doc_links::{Form, Link, Spelled, label, links};
use super::doc_text::{Part, files, page, pages, parts};
use super::examples::{Edit, has_examples};
use super::methods::Calls;
use super::{Callers, Followed, Texts, parts_of};
use crate::move_item::item::display;
use crate::move_item::ownership::Owner;
use crate::move_item::world::{Place, World};
use std::collections::BTreeSet;
use std::ops::Range;
use std::path::PathBuf;

/// The two worlds with the module that a text is about.
struct Around<'a> {
    before: &'a Place,
    after: &'a Place,
}

impl Callers<'_> {
    /// Writes the new path of the item in the documentation of the crates that name it.
    pub fn documentation(&self, calls: &Calls, texts: &mut Texts, done: &mut Followed) {
        let after = self.after(texts);
        let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
        let nodes: Vec<Owner> = after.nodes().cloned().collect();
        for owner in nodes.iter().filter(|it| it.scope.start == 0) {
            if !seen.insert(owner.file.clone()) {
                continue;
            }
            let text = self.text(texts, &owner.file);
            for file in files((&owner.file, &owner.manifest), &text, owner.edition) {
                if seen.insert(file.clone()) {
                    let text = std::fs::read_to_string(&file).unwrap_or_default();
                    let lines = vec![page(&text)];
                    self.write((owner, &file), (&text, lines), (calls, &after), texts, done);
                }
            }
            if self.is_about(&text, calls) {
                let lines = pages(&text, owner.edition);
                let file = &owner.file;
                self.write((owner, file), (&text, lines), (calls, &after), texts, done);
            }
        }
    }

    /// Whether a text can have something to do with the item.
    fn is_about(&self, text: &str, calls: &Calls) -> bool {
        text.contains(self.name) || calls.members.iter().any(|it| text.contains(it.as_str()))
    }

    /// Writes the new path in the pages of `file`, which are about the module of `owner`.
    fn write(
        &self,
        (owner, file): (&Owner, &PathBuf),
        (text, pages): (&str, Vec<Vec<Range<usize>>>),
        (calls, after): (&Calls, &World),
        texts: &mut Texts,
        done: &mut Followed,
    ) {
        let mut edits: Vec<Edit> = Vec::new();
        let mut examples: Vec<Vec<Range<usize>>> = Vec::new();
        let is_source = *file == owner.file;
        let (old, new) = (self.modules_before(owner), self.modules(after, owner));
        for page in &pages {
            let at = page.first().map_or(0, |it| it.start);
            // Documentation is about the module that has it.
            let spans = new.iter().enumerate();
            let spans = spans.filter(|(_, it)| is_source && it.scope().span.contains(&at));
            let index = spans.min_by_key(|(_, it)| it.scope().span.len());
            let index = index.map_or(0, |(it, _)| it);
            let around = old.get(index).zip(new.get(index));
            let around = around.map(|(before, after)| Around { before, after });
            let links = links(text, page);
            if let Some(around) = &around {
                let own = links
                    .iter()
                    .filter_map(|it| self.link(text, it, (around, after)));
                edits.extend(own);
            }
            for part in parts(text, page) {
                let lines = match part {
                    Part::Prose(lines) | Part::Code(lines) => lines,
                    Part::Example(lines) => {
                        let mut all = lines.iter().map(|it| &text[it.clone()]);
                        if all.any(|it| self.is_about(it, calls)) {
                            examples.push(lines);
                        }
                        continue;
                    }
                };
                let Some(around) = &around else { continue };
                for line in lines {
                    let plain = self.paths_in(text, line, (around, after)).into_iter();
                    let is_link = |at: usize| links.iter().any(|it| it.path.contains(&at));
                    edits.extend(plain.filter(|(it, _)| !is_link(it.start)));
                }
            }
        }
        let called = display(self.root, file);
        if has_examples(owner) && !examples.is_empty() {
            let (more, is_lost) = self.examples(owner, &examples, (texts, calls), text);
            edits.extend(more);
            if is_lost {
                done.notes.push(format!(
                    "{called}: an example in the documentation uses `{}`, and other crates can no \
                     longer have it",
                    self.name
                ));
            }
        }
        if edits.is_empty() {
            return;
        }
        edits.sort_by_key(|(it, _)| std::cmp::Reverse(it.start));
        let mut out = text.to_string();
        for (span, by) in edits {
            out.replace_range(span, &by);
        }
        done.notes.push(match is_source {
            true => format!("{called}: its documentation has the new path"),
            false => format!("{called}: has the new path"),
        });
        texts.insert(file.clone(), out);
    }

    /// Whether the path led to the item before the move and no longer does.
    fn is_lost(&self, (around, after): (&Around, &World), parts: &[String]) -> bool {
        let leads = |world: &World, place: &Place, keys: &BTreeSet<String>| {
            let found = match around.is_outer(parts) {
                // It is a path for other crates.
                true => {
                    let own = [&["crate".to_string()], &parts[1..]].concat();
                    let roots = world.places(place.krate(), &[]).into_iter();
                    let found = roots.flat_map(|it| world.follow_from_outside(&it, &own));
                    found.collect()
                }
                false => world.follow_in_code(place, parts, false, u8::MAX),
            };
            found.iter().any(|it| keys.contains(&it.target.key()))
        };
        leads(&self.before, around.before, &self.was()) && !leads(after, around.after, &self.is())
    }

    /// The new path for one that the text has.
    fn new_path(&self, (around, after): (&Around, &World), parts: &[String]) -> Option<String> {
        let owner = &around.after.file.owner;
        let path = self.path_for(std::slice::from_ref(owner))?;
        let path = path.trim_start_matches("::").to_string();
        if around.is_outer(parts) {
            let is_open = self.is_open_to_all(after);
            return is_open.then(|| path.replacen("crate", &owner.module.krate, 1));
        }
        let leads =
            |parts: &[String], is_global: bool| self.leads(after, around.after, (parts, is_global));
        let (own, is_global) = parts_of(&path);
        leads(&own, is_global).then(|| {
            let there = (after, around.after);
            self.nearest(there, (parts, false), (&path, false), &leads)
        })
    }

    /// What to write for a link that goes by the item, `[Shop::open]` as well as `[Shop]`.
    fn link(&self, text: &str, link: &Link, how: (&Around, &World)) -> Option<Edit> {
        let written = &text[link.path.clone()];
        let spelled = Spelled::new(written);
        let names = spelled.names();
        let mut ends = (1..=names.len()).filter(|it| names[it - 1] == self.name);
        let count = ends.find(|it| self.is_lost(how, &names[..*it]))?;
        let path = self.new_path(how, &names[..count])?;
        let place = |it: usize| link.path.start + it;
        let own = place(spelled.parts[0].1.start)..place(spelled.parts[count - 1].1.end);
        let sign = &text[link.path.start..own.start];
        let rest = &text[own.end..link.path.end];
        match &link.form {
            // The text that readers see has the path already.
            Form::Short(_) if count > 1 => Some((own, path)),
            Form::Short(end) => Some((*end..*end, format!("({sign}{path}{rest})"))),
            Form::Named(brackets) => Some((brackets.clone(), format!("({sign}{path}{rest})"))),
            Form::Inline => {
                // "[`take`](crate::b::take)" is told to be too much where the name leads there.
                let shown = text[..link.path.start].strip_suffix("](");
                let shown = shown.and_then(|it| it.rsplit_once('['));
                let is_same = shown.is_some_and(|(_, it)| label(it) == self.name.to_lowercase());
                let is_whole =
                    rest.is_empty() && sign.is_empty() && text[own.end..].starts_with(')');
                let name = [self.name.to_string()];
                let (around, after) = how;
                let is_needless =
                    is_same && is_whole && self.leads(after, around.after, (&name, false));
                Some(match is_needless {
                    true => (own.start - 1..own.end + 1, String::new()),
                    false => (own, path),
                })
            }
        }
    }

    /// The new path for each place in the line `span` of `text` that has the one from before, besides
    /// the links.
    fn paths_in(&self, text: &str, span: Range<usize>, how: (&Around, &World)) -> Vec<Edit> {
        let all = written(&text[span.clone()], self.name).into_iter();
        let all = all.filter(|(parts, _)| parts.len() > 1 && self.is_lost(how, parts));
        let edits = all.filter_map(|(parts, own)| {
            let path = self.new_path(how, &parts)?;
            Some((span.start + own.start..span.start + own.end, path))
        });
        edits.collect()
    }
}

impl Around<'_> {
    /// Whether a path starts with the name of the library that has the text.
    fn is_outer(&self, parts: &[String]) -> bool {
        let owner = &self.after.file.owner;
        parts[0] == owner.module.krate && owner.kind == "lib"
    }
}

/// The paths in `text` that have `name`, down to it, with their places.
fn written(text: &str, name: &str) -> Vec<(Vec<String>, Range<usize>)> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut found = Vec::new();
    for (at, _) in text.match_indices(name) {
        let end = at + name.len();
        let has_more = |it: Option<char>| it.is_some_and(is_word);
        if has_more(text[end..].chars().next()) || has_more(text[..at].chars().next_back()) {
            continue;
        }
        let mut start = at;
        let mut parts = vec![name.to_string()];
        while let Some(above) = text[..start].strip_suffix("::") {
            let word = above.trim_end_matches(is_word).len();
            if word == above.len() {
                break;
            }
            parts.insert(0, above[word..].to_string());
            start = word;
        }
        found.push((parts, start..end));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_in_a_text_is_found_down_to_the_name() {
        let text = "use shop::a::take; retake(a::take::b) [`take`]";
        let found = written(text, "take").into_iter();
        let told = found.map(|(parts, span)| {
            assert_eq!(text[span], parts.join("::"));
            parts.join("::")
        });
        let told: Vec<String> = told.collect();
        assert_eq!(told, ["shop::a::take", "a::take", "take"]);
    }
}
