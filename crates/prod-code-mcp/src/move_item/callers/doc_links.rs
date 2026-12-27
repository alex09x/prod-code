/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The links to code in the prose of documentation.

use super::doc_text::{Part, parts};
use std::collections::BTreeSet;
use std::ops::Range;

/// A link to something in the code, with the place of its path.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::move_item) struct Link {
    pub path: Range<usize>,
    pub form: Form,
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::move_item) enum Form {
    /// "[`Shop`]", which has nothing but the name, with the place behind it.
    Short(usize),
    /// `[the shop][Shop]`, with the place of the second brackets.
    Named(Range<usize>),
    /// `[the shop](Shop)`, or `[shop]: Shop`.
    Inline,
}

/// `fn@shop::open()`
pub(in crate::move_item) struct Spelled<'t> {
    /// `fn`
    pub sign: &'t str,
    /// The names, with their places in the path.
    pub parts: Vec<(String, Range<usize>)>,
}

impl<'t> Spelled<'t> {
    pub fn new(path: &'t str) -> Self {
        let start = path.find('@').map_or(0, |it| it + 1);
        let names = path[start..].trim_end_matches(['(', ')', '!']);
        let mut at = start;
        let parts = names.split("::").map(|it| {
            let span = at..at + it.len();
            at = span.end + 2;
            (it.to_string(), span)
        });
        Self {
            parts: parts.collect(),
            sign: &path[..start.saturating_sub(1)],
        }
    }

    pub fn names(&self) -> Vec<String> {
        self.parts.iter().map(|it| it.0.clone()).collect()
    }
}

/// A label as it is compared: "`Shop`" is `shop`.
pub(super) fn label(text: &str) -> String {
    text.trim_matches('`').trim().to_lowercase()
}

/// The label of a line that gives a link its target, `[shop]: crate::Shop "The shop"`.
fn defined(line: &str) -> Option<&str> {
    let (label, target) = line.trim_start().strip_prefix('[')?.split_once("]:")?;
    let mut words = target.split_whitespace();
    let is_target = words.next().is_some();
    let is_title = words
        .next()
        .is_none_or(|it| it.starts_with(['"', '\'', '(']));
    (is_target && is_title && !target.starts_with(':')).then_some(label)
}

/// The links of a page that no line of its own gives a target, with those lines.
pub(in crate::move_item) fn links(text: &str, page: &[Range<usize>]) -> Vec<Link> {
    let labels = page.iter().filter_map(|it| defined(&text[it.clone()]));
    let labels: BTreeSet<String> = labels.map(label).collect();
    let prose = parts(text, page).into_iter().filter_map(|it| match it {
        Part::Prose(lines) => Some(lines),
        _ => None,
    });
    let found = prose.flatten().flat_map(|line| {
        let links = links_of_line(&text[line.clone()]).into_iter();
        links.map(move |it| it.behind(line.start))
    });
    let is_free = |it: &Link| match &it.form {
        Form::Short(end) => {
            let open = text[..it.path.start].rfind('[').map_or(0, |it| it + 1);
            !labels.contains(&label(&text[open..end - 1]))
        }
        Form::Named(brackets) => {
            !labels.contains(&label(&text[brackets.start + 1..brackets.end - 1]))
        }
        Form::Inline => true,
    };
    found.filter(is_free).collect()
}

impl Link {
    /// The same in a text that has `start` letters more in front.
    fn behind(self, start: usize) -> Self {
        let shifted = |it: Range<usize>| it.start + start..it.end + start;
        Self {
            path: shifted(self.path),
            form: match self.form {
                Form::Short(end) => Form::Short(end + start),
                Form::Named(it) => Form::Named(shifted(it)),
                Form::Inline => Form::Inline,
            },
        }
    }
}

fn links_of_line(line: &str) -> Vec<Link> {
    let own = |start: usize, end: usize| {
        let text = line.get(start..end)?;
        let inner = text.trim().trim_matches('`');
        let start = start + text.find(inner).unwrap_or(0);
        // `HashMap<K, V>` leads to `HashMap`.
        let inner = match inner.split_once('<') {
            Some((path, rest)) if rest.ends_with('>') => path,
            _ => inner,
        };
        is_path(inner).then_some(start..start + inner.len())
    };
    if defined(line).is_some() {
        let start = line.find("]:").map_or(0, |it| it + 2);
        let target = line[start..].trim_start();
        let start = line.len() - target.len();
        let end = target.find(char::is_whitespace).unwrap_or(target.len());
        let path = own(start, start + end);
        let form = Form::Inline;
        return path.map(|path| Link { path, form }).into_iter().collect();
    }
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(open) = line[from..].find('[').map(|it| from + it) {
        let Some(close) = line[open..].find(']').map(|it| open + it) else {
            break;
        };
        // The inner one of `[[a]`.
        let open = line[..close].rfind('[').unwrap_or(open);
        let behind = &line[close + 1..];
        from = close + 1;
        let link = match behind.chars().next() {
            Some('(') => behind.find(')').and_then(|end| {
                // `[open](open())`
                let end = end + usize::from(behind[end + 1..].starts_with(')'));
                let path = own(close + 2, close + 1 + end)?;
                let form = Form::Inline;
                Some(Link { path, form })
            }),
            // The other half of `[one][two]` is no link of its own.
            Some('[') => behind.find(']').and_then(|end| {
                let brackets = close + 1..close + 2 + end;
                from = brackets.end;
                let path = own(brackets.start + 1, brackets.end - 1)?;
                let form = Form::Named(brackets);
                Some(Link { path, form })
            }),
            _ => own(open + 1, close).map(|path| Link {
                path,
                form: Form::Short(close + 1),
            }),
        };
        found.extend(link);
    }
    found
}

/// Whether a link leads to code: `Shop`, `fn@open`, `shop::open()`.
fn is_path(text: &str) -> bool {
    let path = text.split_once('@').map_or(text, |(_, path)| path);
    let path = path
        .strip_suffix("()")
        .or(path.strip_suffix('!'))
        .unwrap_or(path);
    path.split("::").all(|it| {
        let is_word = |it: char| it.is_alphanumeric() || it == '_';
        it.chars().all(is_word) && it.starts_with(|it: char| it.is_alphabetic() || it == '_')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_is_told_from_other_brackets() {
        let told = |text: &str| -> String {
            let page = crate::move_item::callers::doc_text::page(text);
            let found = links(text, &page).into_iter().map(|it| {
                let sign = match it.form {
                    Form::Short(end) => {
                        assert!(text[..end].ends_with(']'));
                        "?"
                    }
                    Form::Named(it) => {
                        assert!(text[it.clone()].starts_with('[') && text[it].ends_with(']'));
                        "!"
                    }
                    Form::Inline => "",
                };
                format!("{}{sign}", &text[it.path])
            });
            found.collect::<Vec<_>>().join(" ")
        };
        for (text, links) in [
            (
                "The [`Shop`] of [a::open()], [it](b::Shop) and [`one`][two].",
                "Shop? a::open()? b::Shop two!",
            ),
            ("[two]: crate::Shop", "crate::Shop"),
            (
                "[two]: crate::Shop \"Two\"\nSee [`Two`] and [it][two] or [Shop].",
                "crate::Shop Shop?",
            ),
            ("[`Shop`]: html/Shop.html#open\n\n[`Shop`] is one.", ""),
            ("[`take`]: gives it, as [`more`]: does", "take? more?"),
            (
                "[open](open()), [x] or [1], [the shop], a[i + 1]",
                "open() x?",
            ),
            (
                "[site](https://a.b/c) [`Vec<u8>`] [`struct@Shop`]",
                "Vec? struct@Shop?",
            ),
            ("[`A`]\n```\na[i]\n```\n[`B`]", "A? B?"),
        ] {
            assert_eq!(told(text), links, "{text}");
        }
        let spelled = Spelled::new("fn@shop::open()");
        assert_eq!(
            (spelled.sign, spelled.names()),
            ("fn", vec!["shop".to_string(), "open".to_string()])
        );
        assert_eq!(spelled.parts[1].1, 9..13);
    }
}
