/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The text of the documentation in a file, line by line and without the signs of the comments.

use crate::move_item::ownership::normalize;
use crate::move_item::rust_syntax::parse;
use ra_ap_syntax::{AstNode, Edition, SyntaxKind, SyntaxNode, SyntaxToken, ast};
use std::ops::Range;
use std::path::{Path, PathBuf};

/// A part of a page, each line by its place in the file.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::move_item) enum Part {
    Prose(Vec<Range<usize>>),
    /// Rust code between ``` signs.
    Example(Vec<Range<usize>>),
    /// Something else between them.
    Code(Vec<Range<usize>>),
}

/// The lines of the page that a comment or an attribute is a part of.
fn lines_of(token: &SyntaxToken) -> Vec<Range<usize>> {
    let text = token.text();
    let start = usize::from(token.text_range().start());
    let place = |from: usize, line: &str| start + from..start + from + line.trim_end().len();
    if token.kind() == SyntaxKind::STRING {
        // `#[doc = "One."]`
        let open = text.find('"').map_or(text.len(), |it| it + 1);
        let inside = text.get(open..text.rfind('"').unwrap_or(0));
        let is_plain = |it: &&str| text.starts_with('r') || !it.contains('\\');
        let Some(inside) = inside.filter(is_plain) else {
            return Vec::new();
        };
        let mut at = open;
        let lines = inside.split('\n').map(|line| {
            let own = place(at, line);
            at += line.len() + 1;
            own
        });
        return lines.collect();
    }
    if text.starts_with("//") {
        return vec![place(3, &text[3..])];
    }
    let inside = &text[3..text.len() - 2];
    let mut at = 3;
    let mut lines = Vec::new();
    for line in inside.split_inclusive('\n') {
        // ` * Five.`
        let blank = line.len() - line.trim_start().len();
        let is_star = at > 3 && line[blank..].starts_with('*');
        let skipped = if is_star { blank + 1 } else { 0 };
        lines.push(place(at + skipped, &line[skipped..]));
        at += line.len();
    }
    lines
}

fn is_page(token: &SyntaxToken) -> bool {
    let text = token.text();
    match token.kind() {
        SyntaxKind::INNER_DOC_COMMENT | SyntaxKind::OUTER_DOC_COMMENT => {
            text.starts_with("//") || (text.ends_with("*/") && text.len() > 4)
        }
        SyntaxKind::STRING => {
            // `#[doc = "One."]`, and `doc` in a `cfg_attr`
            let before = |it: &SyntaxToken| {
                let all = std::iter::successors(it.prev_token(), |it| it.prev_token());
                all.into_iter().find(|it| !it.kind().is_trivia())
            };
            let sign = before(token).filter(|it| it.text() == "=");
            let name = sign.as_ref().and_then(before);
            let mut around = token.parent_ancestors();
            name.is_some_and(|it| it.text() == "doc")
                && around.any(|it| ast::Attr::can_cast(it.kind()))
        }
        _ => false,
    }
}

/// What the documentation with this token is about, and whether it stands in that, as `//!` does. The
/// tokens of a macro tell nothing of the kind.
fn subject(token: &SyntaxToken) -> Option<(SyntaxNode, bool)> {
    let mut around = token.parent_ancestors();
    let own = around.find(|it| ast::AnyAttr::can_cast(it.kind()))?;
    let start = own.text().to_string();
    let is_inside = ["//!", "/*!", "#!"].iter().any(|it| start.starts_with(it));
    Some((own.parent()?, is_inside))
}

/// The pages in the source `text`, each with its lines. All comments and attributes of one item are one.
pub(in crate::move_item) fn pages(text: &str, edition: Edition) -> Vec<Vec<Range<usize>>> {
    let tree = parse(text, edition);
    let tokens = tree.syntax().descendants_with_tokens();
    let mut pages: Vec<Vec<Range<usize>>> = Vec::new();
    let mut last: Option<(SyntaxToken, Option<(SyntaxNode, bool)>)> = None;
    for token in tokens.filter_map(|it| it.into_token()).filter(is_page) {
        let sign = |it: &SyntaxToken| it.text().get(..3).map(String::from);
        let own = subject(&token);
        let is_next = last.as_ref().is_some_and(|(it, known)| {
            let between = it.text_range().end().into()..token.text_range().start().into();
            let between: &str = &text[between];
            let is_near = between.trim().is_empty() && between.matches('\n').count() == 1;
            (own.is_some() && *known == own) || (is_near && sign(it) == sign(&token))
        });
        let lines = lines_of(&token);
        match pages.last_mut().filter(|_| is_next) {
            Some(page) => page.extend(lines),
            None => pages.push(lines),
        }
        last = Some((token, own));
    }
    pages
}

/// The lines of a file that is a page as a whole.
pub(super) fn page(text: &str) -> Vec<Range<usize>> {
    let mut at = 0;
    let lines = text.split_inclusive('\n').map(|line| {
        let start = at;
        at += line.len();
        start..start + line.trim_end().len()
    });
    lines.collect()
}

/// Whether ``` with these words starts an example, which `cargo test` compiles.
fn is_rust(words: &str) -> bool {
    const WORDS: [&str; 6] = [
        "rust",
        "should_panic",
        "no_run",
        "compile_fail",
        "standalone_crate",
        "test_harness",
    ];
    let words = words.trim_matches(['{', '}', ' ']);
    let mut words = words.split([',', ' ', '\t']).filter(|it| !it.is_empty());
    words.all(|it| {
        let is_other = it.starts_with("edition") || it.starts_with("ignore") || it.starts_with('E');
        WORDS.contains(&it) || is_other
    })
}

/// The page `lines` of `text` with its examples apart.
pub(in crate::move_item) fn parts(text: &str, lines: &[Range<usize>]) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut open: Option<(String, bool)> = None;
    let mut known: Vec<Range<usize>> = Vec::new();
    // `#![cfg_attr(not(feature = "std"), doc = "```ignore")]`
    let is_choice = |line: &Range<usize>| {
        let before = &text[..line.start];
        let own = before.rfind("cfg_attr").map(|it| &before[it..]);
        own.is_some_and(|it| !it.contains(']'))
    };
    let mut is_first_choice = false;
    for line in lines {
        let content = text[line.clone()].trim_start();
        let sign = content.chars().next().filter(|it| matches!(it, '`' | '~'));
        let count = sign.map_or(0, |sign| {
            content.chars().take_while(|it| *it == sign).count()
        });
        let words = &content[count..];
        let is_end = |fence: &str| content.starts_with(fence) && words.trim().is_empty();
        match &mut open {
            None if count >= 3 && !words.contains('`') => {
                is_first_choice = is_choice(line);
                known.push(line.clone());
                parts.push(Part::Prose(std::mem::take(&mut known)));
                open = Some((content[..count].to_string(), is_rust(words)));
            }
            // The other builds have this one in the place of the one before it.
            Some((_, is_example))
                if count >= 3 && known.is_empty() && is_first_choice && is_choice(line) =>
            {
                *is_example |= is_rust(words);
                if let Some(Part::Prose(above)) = parts.last_mut() {
                    above.push(line.clone());
                }
            }
            Some((fence, is_example)) if is_end(fence) => {
                let own = std::mem::take(&mut known);
                parts.push(match is_example {
                    true => Part::Example(own),
                    false => Part::Code(own),
                });
                known.push(line.clone());
                open = None;
            }
            _ => known.push(line.clone()),
        }
    }
    parts.push(match open {
        Some((_, true)) => Part::Example(known),
        Some((_, false)) => Part::Code(known),
        None => Part::Prose(known),
    });
    parts.retain(|it| match it {
        Part::Prose(lines) | Part::Example(lines) | Part::Code(lines) => !lines.is_empty(),
    });
    parts
}

/// The files that `#![doc = include_str!("../README.md")]` brings.
pub(super) fn files(
    (file, manifest): (&Path, &Path),
    text: &str,
    edition: Edition,
) -> Vec<PathBuf> {
    if !text.contains("include_str!") {
        return Vec::new();
    }
    let tree = parse(text, edition);
    let attributes = tree.syntax().descendants().filter_map(ast::Attr::cast);
    let files = attributes.filter_map(|it| {
        let whole = it.syntax().text().to_string();
        let inside = whole
            .contains("doc")
            .then(|| whole.split_once("include_str!"))??
            .1;
        // `concat!(env!("CARGO_MANIFEST_DIR"), "/README.md")`
        let texts: Vec<&str> = inside.split('"').skip(1).step_by(2).collect();
        let (last, others) = texts.split_last()?;
        let folder = match others.first() {
            Some(&"CARGO_MANIFEST_DIR") => manifest.parent()?,
            _ => file.parent()?,
        };
        Some(normalize(&folder.join(last.trim_start_matches('/'))))
    });
    files.filter(|it| it.is_file()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_found_by_its_comments() {
        let text = "//! One.\n//! Two.\n// no\nfn f() { let a = \"\n/// no\n\"; }\n    /// Three.\n\
                    /** Four\n * five */\n#[doc = \"Six.\"]\nmacro! { /// Seven.\r\n a }\n//// no\n/**/\n";
        let told = pages(text, Edition::CURRENT).into_iter().map(|page| {
            let lines = page.into_iter().map(|it| &text[it]);
            lines.collect::<Vec<_>>().join("|")
        });
        let told: Vec<String> = told.collect();
        assert_eq!(told, [" One.| Two.", " Three.| Four| five|Six.", " Seven."]);
    }

    #[test]
    fn a_page_goes_on_behind_another_attribute() {
        let text = "//! One.\n#![allow(a)]\n#![doc = \"Two.\nThree.\"]\n#![doc = r#\"\\Four\"#]\n\n//! Five.\n\n\
                    /// Six.\n#[inline]\n/// Seven.\nfn f() {\n    //! Eight.\n}\n/// Nine.\nfn g() {}\n\
                    bitflags! {\n    /// Ten.\n    const A = 1;\n    /// Eleven.\n    const B = 2;\n}\n";
        let told = pages(text, Edition::CURRENT).into_iter().map(|page| {
            let lines = page.into_iter().map(|it| &text[it]);
            lines.collect::<Vec<_>>().join("|")
        });
        let told: Vec<String> = told.collect();
        let wanted = [
            " One.|Two.|Three.|\\Four| Five.",
            " Six.| Seven.",
            " Eight.",
            " Nine.",
            " Ten.",
            " Eleven.",
        ];
        assert_eq!(told, wanted);
    }

    #[test]
    fn two_attributes_can_begin_one_example() {
        let text = "//! One.\n#![cfg_attr(a, doc = \"```\")]\n#![cfg_attr(not(a), doc = \"```ignore\")]\n\
                    //! let a = 1;\n//! ```\n//! Two.\n//! ```\n//! ```\n//! Three.\n";
        let page = pages(text, Edition::CURRENT).remove(0);
        let told = parts(text, &page).into_iter().map(|it| {
            let (sign, lines) = match it {
                Part::Prose(it) => ("-", it),
                Part::Example(it) => ("!", it),
                Part::Code(it) => ("?", it),
            };
            let lines = lines.into_iter().map(|it| text[it].trim());
            format!("{sign}{}", lines.collect::<Vec<_>>().join("|"))
        });
        let told: Vec<String> = told.collect();
        let wanted = [
            "-One.|```|```ignore",
            "!let a = 1;",
            "-```|Two.|```",
            "-```|Three.",
        ];
        assert_eq!(told, wanted);
    }

    #[test]
    fn a_page_has_examples() {
        let text = "One.\n```\nlet a = 1;\n```\ntwo ```c```\n~~~ rust,no_run\nb\n```\n~~~\n```json\n{}\n```\n";
        let told = parts(text, &page(text)).into_iter().map(|it| {
            let (sign, lines) = match it {
                Part::Prose(it) => ("-", it),
                Part::Example(it) => ("!", it),
                Part::Code(it) => ("?", it),
            };
            let lines = lines.into_iter().map(|it| &text[it]);
            format!("{sign}{}", lines.collect::<Vec<_>>().join("|"))
        });
        let told: Vec<String> = told.collect();
        assert_eq!(
            told,
            [
                "-One.|```",
                "!let a = 1;",
                "-```|two ```c```|~~~ rust,no_run",
                "!b|```",
                "-~~~|```json",
                "?{}",
                "-```"
            ]
        );
    }
}
