/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use crate::fixture::builder::lexer::Source;

/// Byte offset after file comments and inner attributes, leaving outer item docs/attributes
/// attached to their declaration. Inner attributes may occupy several lines (#1147). A comment
/// that touches the first item belongs to that.
pub(super) fn preamble_end(text: &str) -> usize {
    let mark = text.len() - super::rust_syntax::without_mark(text).len();
    let mut at = match text.starts_with("#!") && !text.starts_with("#![") {
        true => text.find('\n').map_or(text.len(), |it| it + 1),
        false => mark,
    };
    // Where the comment starts that goes on up to here.
    let mut comment: Option<usize> = None;
    loop {
        let blank = text[at..].len() - text[at..].trim_start().len();
        if text[at..at + blank].contains('\n') {
            comment = None;
        }
        at += blank;
        let rest = &text[at..];
        let is_inner = rest.starts_with("//!") || rest.starts_with("/*!");
        if rest.starts_with("//") && !rest.starts_with("///") {
            comment = (!is_inner).then(|| comment.unwrap_or(at));
            at += rest.find('\n').map_or(rest.len(), |i| i + 1);
        } else if rest.starts_with("/*") && !rest.starts_with("/**") {
            let mut depth = 1;
            let mut end = 2;
            while end < rest.len() && depth > 0 {
                if rest[end..].starts_with("/*") {
                    depth += 1;
                    end += 2;
                } else if rest[end..].starts_with("*/") {
                    depth -= 1;
                    end += 2;
                } else {
                    end += rest[end..].chars().next().unwrap().len_utf8();
                }
            }
            comment = (!is_inner).then(|| comment.unwrap_or(at));
            at = super::rust_syntax::line_end(text, at + end);
        } else if rest.starts_with("#![") {
            let Ok(source) = Source::new(rest) else { break };
            let Some(close) = source.close_of(2) else {
                break;
            };
            at += source.tokens[close].end;
            comment = None;
        } else {
            break;
        }
    }
    match comment.filter(|_| at < text.len()) {
        Some(start) if !is_of_file(&text[start..at]) => start,
        _ => at,
    }
}

/// What a comment about the rights to a file says.
const RIGHTS: [&str; 6] = [
    "copyright",
    "spdx-license",
    "licensed under",
    "mit license",
    "apache license",
    "all rights reserved",
];

/// What one says that a tool has written.
const MADE: [&str; 2] = ["@generated", "do not edit"];

fn says(comment: &str, signs: &[&str]) -> bool {
    let comment = comment.to_ascii_lowercase();
    signs.iter().any(|it| comment.contains(it))
}

/// Whether a comment is for the whole file, although it touches the first item.
fn is_of_file(comment: &str) -> bool {
    says(comment, &RIGHTS) || says(comment, &MADE)
}

/// The comment about the rights at the head of a file, with the end of its last line.
pub(crate) fn notice(text: &str) -> Option<String> {
    let text = super::rust_syntax::without_mark(text);
    let start = match text.starts_with("#!") && !text.starts_with("#![") {
        true => text.find('\n').map_or(text.len(), |it| it + 1),
        false => 0,
    };
    let head = text[start..].trim_start();
    let end = match () {
        () if head.starts_with("/*") && !head.starts_with("/**") && !head.starts_with("/*!") => {
            super::rust_syntax::line_end(head, head.find("*/")? + 2)
        }
        () => {
            let lines = head.split_inclusive('\n');
            let own = lines.take_while(|it| {
                it.starts_with("//") && !it.starts_with("///") && !it.starts_with("//!")
            });
            own.map(str::len).sum()
        }
    };
    let comment = &head[..end];
    let is_whole = comment.ends_with('\n');
    (is_whole && says(comment, &RIGHTS) && !says(comment, &MADE)).then(|| comment.to_string())
}

#[cfg(test)]
mod tests {
    use super::{notice, preamble_end};

    #[test]
    fn a_new_file_goes_on_under_the_notice_of_the_old_one() {
        for (head, rest, is_one) in [
            (
                "/*\n * The shop\n * Copyright (c) 2026 A\n */\n",
                "\n//! Of the shop.\nuse a::b;\n",
                true,
            ),
            (
                "// Copyright 2026 The Shop\r\n// MIT License\r\n",
                "\r\nuse a::b;\r\n",
                true,
            ),
            ("// SPDX-License-Identifier: MIT\n", "fn f() {}\n", true),
            ("", "// Of the shop.\n\n// Copyright\nfn f() {}\n", false),
            ("", "// @generated, copyright 2026\nfn f() {}\n", false),
            ("", "//! Copyright 2026\nfn f() {}\n", false),
            ("", "fn f() {}\n// Copyright\n", false),
        ] {
            let found = notice(&format!("{head}{rest}"));
            assert_eq!(found.as_deref(), is_one.then_some(head), "{rest}");
        }
        let marked = "\u{feff}#!/usr/bin/env run\n// Copyright 2026 A\nfn f() {}\n";
        assert_eq!(notice(marked), Some("// Copyright 2026 A\n".to_string()));
    }

    #[test]
    fn a_comment_that_touches_the_first_item_is_no_head() {
        for (head, rest) in [
            ("// Of the shop.\n\n", "// Adds one.\npub fn f() {}\n"),
            (
                "//! Of the shop.\n",
                "// Adds one.\n/// Adds.\npub fn f() {}\n",
            ),
            ("", "/* Adds one. */\npub fn f() {}\n"),
            ("#![allow(dead_code)]\n", "// One.\n// Two.\nmod a;\n"),
            (
                "// Copyright 2026 The Shop\n// Authors.\n",
                "pub fn f() {}\n",
            ),
            ("/* SPDX-License-Identifier: MIT */\n", "use a::b;\n"),
            ("#!/usr/bin/env run\n", "// Adds one.\nfn f() {}\n"),
            ("// Of the shop.\n", ""),
            ("", "/// Adds.\npub fn f() {}\n"),
            ("\u{feff}", "pub fn f() {}\n"),
        ] {
            let text = format!("{head}{rest}");
            let at = preamble_end(&text);
            assert_eq!(text[..at].trim_end(), head.trim_end(), "{text}");
            assert_eq!(text[at..].trim_start(), rest, "{text}");
        }
    }
}
