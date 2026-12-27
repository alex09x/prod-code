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
use ra_ap_syntax::{AstNode, Edition, SyntaxKind, SyntaxToken, ast};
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
        let inside = text.trim_matches('"');
        let is_plain = !inside.contains('\\') && text.len() >= 2;
        return is_plain.then(|| place(1, inside)).into_iter().collect();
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

/// The pages in the source `text`, each with its lines.
pub(in crate::move_item) fn pages(text: &str, edition: Edition) -> Vec<Vec<Range<usize>>> {
    let tree = parse(text, edition);
    let tokens = tree.syntax().descendants_with_tokens();
    let mut pages: Vec<Vec<Range<usize>>> = Vec::new();
    let mut last: Option<SyntaxToken> = None;
    for token in tokens.filter_map(|it| it.into_token()).filter(is_page) {
        let sign = |it: &SyntaxToken| it.text().get(..3).map(String::from);
        let is_next = last.as_ref().is_some_and(|it| {
            let between = it.text_range().end().into()..token.text_range().start().into();
            let between: &str = &text[between];
            let is_near = between.trim().is_empty() && between.matches('\n').count() == 1;
            is_near && sign(it) == sign(&token)
        });
        let lines = lines_of(&token);
        match pages.last_mut().filter(|_| is_next) {
            Some(page) => page.extend(lines),
            None => pages.push(lines),
        }
        last = Some(token);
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
    for line in lines {
        let content = text[line.clone()].trim_start();
        let sign = content.chars().next().filter(|it| matches!(it, '`' | '~'));
        let count = sign.map_or(0, |sign| {
            content.chars().take_while(|it| *it == sign).count()
        });
        let words = &content[count..];
        let is_end = |fence: &str| content.starts_with(fence) && words.trim().is_empty();
        match &open {
            None if count >= 3 && !words.contains('`') => {
                known.push(line.clone());
                parts.push(Part::Prose(std::mem::take(&mut known)));
                open = Some((content[..count].to_string(), is_rust(words)));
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
        assert_eq!(
            told,
            [" One.| Two.", " Three.", " Four| five", "Six.", " Seven."]
        );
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
