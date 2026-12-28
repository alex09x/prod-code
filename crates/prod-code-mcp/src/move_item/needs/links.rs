/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The links in the documentation of an item. They go by the names of its module.

use super::ways::{Way, declared, way};
use super::{Moving, Needs};
use crate::move_item::callers::doc_links::{Form, Link, Spelled, links};
use crate::move_item::callers::doc_text::pages;
use crate::move_item::world::{Found, Place, Target};
use ra_ap_syntax::SyntaxKind::ITEM_LIST;
use ra_ap_syntax::{Edition, SyntaxNode};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

impl Moving<'_> {
    /// Writes the paths of the links that lead on from the old module alone.
    pub(super) fn links(&self, node: &SyntaxNode, needs: &mut Needs) {
        let text = node.text().to_string();
        let start = usize::from(node.text_range().start());
        let found = pages(&text, self.old.file.edition).into_iter();
        let found = found.flat_map(|page| links(&text, &page));
        for link in found.collect::<Vec<_>>() {
            // Those in a module of the item go by its names.
            let at = ((start + link.path.start) as u32).into();
            let token = node.token_at_offset(at).right_biased();
            let above = token.into_iter().flat_map(|it| it.parent_ancestors());
            let mut above = above.take_while(|it| it != node);
            if above.any(|it| it.kind() == ITEM_LIST) {
                continue;
            }
            let written = &text[link.path.clone()];
            let Some(path) = self.path_of(written) else {
                continue;
            };
            let known = needs.imports.iter().any(|it| {
                let name = it.name.as_deref();
                name.is_some_and(|it| written.split("::").next() == Some(it))
            });
            if known {
                continue;
            }
            let (span, by) = by_path(link, path);
            needs.edits.push((start + span.start..start + span.end, by));
        }
    }

    /// The path for the new module, when `written` leads from the old one only.
    fn path_of(&self, written: &str) -> Option<String> {
        let follow = |place: &Place, parts: &[String]| {
            let world = self.world;
            world.follow_in_code(place, parts, false, u8::MAX)
        };
        let is_itself = |it: &Found| match &it.target {
            Target::Item(place, index) => {
                place.is(self.old) && place.scope().items[*index].span == self.item.span
            }
            _ => false,
        };
        let stays = |parts: &[String], was: &[Found]| {
            keys(was) == keys(&follow(self.new, parts)) || was.iter().any(is_itself)
        };
        let path = |name: &str, found: &Found| match way(self, name, found) {
            Way::Path(path) => path.split(" as ").next().map(String::from),
            Way::Free => None,
            Way::Closed => declared(&found.target),
        };
        path_for(written, &|it| follow(self.old, it), &stays, &path)
    }
}

/// What these are called, each once.
pub(in crate::move_item) fn keys(found: &[Found]) -> BTreeSet<String> {
    found.iter().map(|it| it.target.key()).collect()
}

/// The path for a link `written` that leads somewhere else in its new place. What it led to in the old
/// one tells `follow`, `stays` whether it goes on doing so, and `path` how to call something by name.
pub(in crate::move_item) fn path_for(
    written: &str,
    follow: &dyn Fn(&[String]) -> Vec<Found>,
    stays: &dyn Fn(&[String], &[Found]) -> bool,
    path: &dyn Fn(&str, &Found) -> Option<String>,
) -> Option<String> {
    let spelled = Spelled::new(written);
    let sign = match spelled.sign {
        "" if written.ends_with("()") => "fn",
        "" if written.ends_with('!') => "macro",
        sign => sign,
    };
    let parts = spelled.names();
    // `Shop::open` goes by `Shop`, and leads to that here.
    let known = (1..=parts.len()).rev().find_map(|count| {
        let found = follow(&parts[..count]);
        let is_same = count > 1 && keys(&follow(&parts[..count - 1])) == keys(&found);
        (!found.is_empty() && !is_same).then_some((count, found))
    });
    let (count, was) = known?;
    // `slice::sort` beside a `mod slice` that has none is that of the language.
    let is_module = |it: &Found| matches!(it.target, Target::Module(_));
    if (count < parts.len() && was.iter().any(is_module)) || stays(&parts[..count], &was) {
        return None;
    }
    let path = path(parts.get(count - 1)?, was.first()?)?;
    let path = path.trim_start_matches("::");
    let rest = parts[count..].iter().map(|it| format!("::{it}"));
    let sign = match sign {
        "" => String::new(),
        sign => format!("{sign}@"),
    };
    Some(format!("{sign}{path}{}", rest.collect::<String>()))
}

/// What to write where for the `link` to go by the `path`.
pub(in crate::move_item) fn by_path(link: Link, path: String) -> (Range<usize>, String) {
    match link.form {
        Form::Short(end) => (end..end, format!("({path})")),
        Form::Named(brackets) => (brackets, format!("({path})")),
        Form::Inline => (link.path, path),
    }
}

/// The first names of the paths that the documentation links to, with their places.
pub(in crate::move_item) fn linked(text: &str, edition: Edition) -> Vec<Range<usize>> {
    let all = pages(text, edition).into_iter();
    let all = all.flat_map(|page| links(text, &page));
    all.map(|it| first_of(text, &it.path)).collect()
}

/// The first name of the path at that place.
fn first_of(text: &str, path: &Range<usize>) -> Range<usize> {
    let first = Spelled::new(&text[path.clone()]).parts[0].1.clone();
    path.start + first.start..path.start + first.end
}

/// `text` with the whole paths in the links that start with one of the `names`, as far as they stand
/// at places that count.
pub(in crate::move_item) fn relinked(
    text: &str,
    names: &BTreeMap<String, String>,
    counts: impl Fn(usize) -> bool,
    edition: Edition,
) -> String {
    let mut out = text.to_string();
    let all = pages(text, edition).into_iter();
    let all: Vec<_> = all.flat_map(|page| links(text, &page)).collect();
    for link in all.into_iter().rev() {
        let name = first_of(text, &link.path);
        let path = names.get(&text[name.clone()]);
        let Some(path) = path.filter(|_| counts(name.start)) else {
            continue;
        };
        let path = path.trim_start_matches("::");
        let sign = &text[link.path.start..name.start];
        let rest = &text[name.end..link.path.end];
        match link.form {
            // `struct@Shop` is the text that readers see, once a path stands behind it.
            Form::Short(end) => {
                out.insert_str(end, &format!("({sign}{path}{rest})"));
                out.replace_range(link.path.start..name.start, "");
            }
            Form::Named(brackets) => {
                out.replace_range(brackets, &format!("({sign}{path}{rest})"));
            }
            Form::Inline => out.replace_range(name, path),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_goes_by_the_whole_path() {
        let names = BTreeMap::from([("Shop".to_string(), "crate::a::Shop".to_string())]);
        let text = "/// [`Shop`], [it](Shop::new()), [`struct@Shop`], [`Shop<T>`] and [`Shops`].\n\
                    ///\n/// [two]: Shop\nfn f() {}\n/// [Shop]\nfn g() {}\n";
        let last = text.rfind("[Shop]").unwrap();
        assert_eq!(
            relinked(text, &names, |at| at < last, Edition::CURRENT),
            "/// [`Shop`](crate::a::Shop), [it](crate::a::Shop::new()), \
             [`Shop`](struct@crate::a::Shop), [`Shop<T>`](crate::a::Shop) and [`Shops`].\n\
             ///\n/// [two]: crate::a::Shop\nfn f() {}\n/// [Shop]\nfn g() {}\n"
        );
    }
}
