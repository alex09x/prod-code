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
use crate::move_item::callers::doc_links::{Form, Spelled, links};
use crate::move_item::callers::doc_text::pages;
use crate::move_item::world::{Found, Target};
use ra_ap_syntax::SyntaxKind::ITEM_LIST;
use ra_ap_syntax::{Edition, SyntaxNode};
use std::collections::BTreeMap;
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
            let place = |it: Range<usize>| start + it.start..start + it.end;
            needs.edits.push(match link.form {
                Form::Short(end) => (place(end..end), format!("({path})")),
                Form::Named(brackets) => (place(brackets), format!("({path})")),
                Form::Inline => (place(link.path), path),
            });
        }
    }

    /// The path for the new module, when `written` leads from the old one only.
    fn path_of(&self, written: &str) -> Option<String> {
        let spelled = Spelled::new(written);
        let sign = match spelled.sign {
            "" if written.ends_with("()") => "fn",
            "" if written.ends_with('!') => "macro",
            sign => sign,
        };
        let parts = spelled.names();
        let keys = |found: &[Found]| -> Vec<String> {
            let mut keys: Vec<String> = found.iter().map(|it| it.target.key()).collect();
            keys.sort();
            keys.dedup();
            keys
        };
        // `Shop::open` goes by `Shop`, and leads to that here.
        let follow = |count: usize| {
            self.world
                .follow_in_code(self.old, &parts[..count], false, u8::MAX)
        };
        let known = (1..=parts.len()).rev().find_map(|count| {
            let found = follow(count);
            let is_same = count > 1 && keys(&follow(count - 1)) == keys(&found);
            (!found.is_empty() && !is_same).then_some((count, found))
        });
        let (count, was) = known?;
        // `slice::sort` beside a `mod slice` that has none is that of the language.
        let is_module = |it: &Found| matches!(it.target, Target::Module(_));
        if count < parts.len() && was.iter().any(is_module) {
            return None;
        }
        let is = self
            .world
            .follow_in_code(self.new, &parts[..count], false, u8::MAX);
        if keys(&was) == keys(&is) {
            return None;
        }
        let is_itself = |it: &Found| match &it.target {
            Target::Item(place, index) => {
                place.is(self.old) && place.scope().items[*index].span == self.item.span
            }
            _ => false,
        };
        if was.iter().any(is_itself) {
            return None;
        }
        let first = was.first()?;
        let path = match way(self, parts.get(count - 1)?, first) {
            Way::Path(path) => path.split(" as ").next().map(String::from)?,
            Way::Free => return None,
            Way::Closed => declared(&first.target)?,
        };
        let path = path.trim_start_matches("::");
        let rest = parts[count..].iter().map(|it| format!("::{it}"));
        let sign = match sign {
            "" => String::new(),
            sign => format!("{sign}@"),
        };
        Some(format!("{sign}{path}{}", rest.collect::<String>()))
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
