/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Where a declaration is in its file: its documentation and attributes, its header, its body.

use super::code::Code;
use crate::parameter_object::Language;
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Decl {
    /// Where its comments and attributes begin, at the start of their first line.
    pub outer: usize,
    /// Where the declaration itself begins, without them.
    pub head: usize,
    /// Its end, with the `;` or `,` after it.
    pub end: usize,
    /// Whether it has its lines to itself.
    pub own_lines: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Body {
    /// The brackets of `{ ... }`.
    Braces { open: usize, close: usize },
    /// A Python suite: the colon, where the statements begin and where they end. The statements
    /// begin on the colon's own line when `inline`.
    Suite {
        colon: usize,
        start: usize,
        end: usize,
        inline: bool,
    },
}

impl Decl {
    /// From the range a language server gives, which may or may not hold the comments, the
    /// attributes and the keyword before the name.
    pub fn locate(code: &Code, range: Range<usize>, name: usize) -> Self {
        let head = after_attributes(code, range.start.min(name), name);
        let line = code.line_start(head);
        let shares_line = |from: usize, to: usize| {
            (from..to).any(|at| matches!(code.code(at), Some(b'{' | b'}' | b';' | b',')))
        };
        let mut end = range.end.max(name);
        // Pyright gives a variable the range of its name.
        if code.language == Language::Python
            && let Some(at) = code.first_code(end, code.line_end(end))
            && matches!(code.code(at), Some(b':' | b'='))
        {
            end = code.statement_end(at);
        }
        if let Some(at) = code.first_code(end, code.line_end(end))
            && matches!(code.code(at), Some(b';' | b','))
        {
            end = at + 1;
        }
        let own_lines =
            !shares_line(line, head) && code.first_code(end, code.line_end(end)).is_none();
        if !own_lines {
            return Self {
                outer: head,
                head,
                end,
                own_lines,
            };
        }
        let indent = code.indent(line).len();
        Self {
            outer: attached_above(code, line),
            head: line + indent,
            end,
            own_lines,
        }
    }

    pub fn body(&self, code: &Code) -> Option<Body> {
        if code.language == Language::Python {
            return self.suite(code);
        }
        let mut last = None;
        let mut at = self.head;
        while at < self.end {
            match code.code(at) {
                Some(open @ (b'(' | b'[' | b'{')) => {
                    let close = code.close_of(at)?;
                    if open == b'{' {
                        last = Some(Body::Braces { open: at, close });
                    }
                    at = close + 1;
                }
                _ => at += 1,
            }
        }
        // The body is what the declaration ends with; an object in the middle is not one.
        let Some(Body::Braces { close, .. }) = last else {
            return None;
        };
        (close + 1..self.end)
            .all(|at| matches!(code.code(at), None | Some(b';' | b',' | b')')))
            .then_some(last)
            .flatten()
    }

    fn suite(&self, code: &Code) -> Option<Body> {
        let mut at = self.head;
        let colon = loop {
            match code.code(at) {
                Some(b'(' | b'[' | b'{') => at = code.close_of(at)?,
                Some(b':') => break at,
                _ if at >= self.end => return None,
                _ => {}
            }
            at += 1;
        };
        let rest = code.text[colon + 1..code.line_end(colon)].trim();
        let inline = !rest.is_empty() && !rest.starts_with('#');
        let start = if inline {
            colon + 1
        } else {
            code.next_line(colon)
        };
        (start <= self.end).then_some(Body::Suite {
            colon,
            start,
            end: self.end,
            inline,
        })
    }
}

/// The end of the documentation string a Python suite begins with.
pub(super) fn docstring(code: &Code, start: usize, end: usize) -> Option<Range<usize>> {
    let text = &code.text[start..end];
    let at = start + text.len() - text.trim_start().len();
    let rest = &code.text[at..end];
    let quoted = rest.trim_start_matches(['r', 'R', 'u', 'U']);
    let prefix = rest.len() - quoted.len();
    let quote = ["\"\"\"", "'''", "\"", "'"]
        .into_iter()
        .find(|quote| quoted.starts_with(quote))?;
    let mut from = at + prefix + quote.len();
    loop {
        let found = from + code.text[from..end].find(quote)?;
        let escapes = code.text[..found].len() - code.text[..found].trim_end_matches('\\').len();
        if escapes.is_multiple_of(2) {
            return Some(at..found + quote.len());
        }
        from = found + 1;
    }
}

/// The first code from `at` on that is no attribute or decorator, at most `name`.
fn after_attributes(code: &Code, at: usize, name: usize) -> usize {
    let mut at = at;
    while let Some(first) = code.first_code(at, name) {
        let rest = &code.text[first..];
        let bracket = match code.language {
            Language::Rust if rest.starts_with("#[") => Some(first + 1),
            Language::Cpp | Language::C if rest.starts_with("[[") => Some(first),
            _ => None,
        };
        if let Some(open) = bracket {
            match code.close_of(open) {
                Some(close) if close < name => at = close + 1,
                _ => return first,
            }
        } else if rest.starts_with('@') && !rest.starts_with("@interface") {
            let word = first
                + 1
                + rest[1..]
                    .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.')))
                    .unwrap_or(rest.len() - 1);
            at = match code.code(word) {
                Some(b'(') => code.close_of(word).map_or(word, |close| close + 1),
                _ => word,
            };
        } else {
            return first;
        }
    }
    name
}

/// Whether a trimmed line begins an attribute, decorator or template header.
fn begins_attribute(code: &Code, line: &str) -> bool {
    match code.language {
        Language::Rust => line.starts_with("#["),
        Language::C | Language::Cpp => line.starts_with("[[") || line.starts_with("template"),
        Language::Go => false,
        _ => line.starts_with('@'),
    }
}

/// The first of the comment and attribute lines right above the line at `line`.
fn attached_above(code: &Code, line: usize) -> usize {
    let mut top = line;
    while top > 0 {
        let start = code.line_start(top - 1);
        let content = code.line(start).trim();
        if content.is_empty() || content.starts_with("//!") || content.starts_with("#!") {
            break;
        }
        match code.last_code(start, top) {
            None => {
                // A comment, or a string that only looks like one. A block begins where its
                // opening mark is.
                let begin = match code.language {
                    Language::Python if content.starts_with('#') => start,
                    Language::Python => break,
                    _ if content.starts_with("//") => start,
                    _ if content.ends_with("*/") => code.text[..top].rfind("/*").unwrap_or(start),
                    _ => break,
                };
                let begin_line = code.line_start(begin);
                if code.first_code(begin_line, top).is_some() || content.starts_with("/*!") {
                    break;
                }
                top = begin_line;
            }
            Some(last) => {
                // An attribute, whose brackets may span lines.
                let begin = match code.code(last) {
                    Some(b')' | b']') => code.open_of(last).unwrap_or(last),
                    _ => last,
                };
                let begin_line = code.line_start(begin);
                if !begins_attribute(code, code.line(begin_line).trim_start()) {
                    break;
                }
                top = begin_line;
            }
        }
    }
    top
}
