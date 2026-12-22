/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Spans that put text beside a declaration or take one away.

use super::code::{Code, reindent};
use super::decl::Decl;
use super::spans::Span;
use crate::parameter_object::Language;

pub(super) fn span(start: usize, end: usize, text: &str) -> Span {
    Span {
        start,
        end,
        text: text.to_string(),
    }
}

/// `text` on lines of its own after the line of `end`, behind a blank line when `apart` and one
/// of the two has several lines.
pub(super) fn after(code: &Code, end: usize, text: &str, indent: &str, apart: bool) -> Span {
    let text = reindent(text, indent);
    let at = code.line_end(end);
    let at = at - usize::from(code.text[..at].ends_with('\r'));
    let above = code.line(code.line_start(end)).trim();
    let many = text.contains('\n') || matches!(above, "}" | "};" | "})" | "});");
    let gap = if apart && (many || code.language == Language::Python) {
        "\n\n"
    } else {
        "\n"
    };
    span(at, at, &format!("{gap}{text}"))
}

/// The declaration with its comments and its line, and one of two blank lines around it.
pub(super) fn deletion(code: &Code, decl: &Decl) -> Span {
    let mut end = code.next_line(decl.end);
    let above_is_blank =
        decl.outer == 0 || code.line(code.line_start(decl.outer - 1)).trim().is_empty();
    if above_is_blank && end < code.text.len() && code.line(end).trim().is_empty() {
        end = code.next_line(end);
    }
    span(decl.outer, end, "")
}

/// A body given with its own braces is the same body.
pub(super) fn without_braces(language: Language, text: &str) -> &str {
    let trimmed = text.trim();
    let mask = crate::caller_migration::mask::lexical_code_mask(trimmed, language);
    if !trimmed.starts_with('{') {
        return text;
    }
    let mut depth = 0usize;
    for (at, byte) in trimmed.bytes().enumerate().filter(|(at, _)| mask[*at]) {
        match byte {
            b'{' => depth += 1,
            b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth == 0 && at + 1 < trimmed.len() {
            return text;
        }
    }
    match trimmed
        .strip_prefix('{')
        .and_then(|text| text.strip_suffix('}'))
    {
        Some(inner) if depth == 0 && !inner.trim().is_empty() => inner,
        _ => text,
    }
}
