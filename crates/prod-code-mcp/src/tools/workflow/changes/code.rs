/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A file's text with its code told apart from comments and strings, and the lines, brackets and
//! indentation that symbol edits are placed by.

use crate::parameter_object::Language;
use anyhow::{Context, Result};
use std::path::Path;

pub(super) struct Code<'a> {
    pub text: &'a str,
    pub language: Language,
    mask: Vec<bool>,
}

impl<'a> Code<'a> {
    pub fn new(rel: &str, text: &'a str) -> Result<Self> {
        let language = Language::of(Path::new(rel)).with_context(|| {
            format!("symbol and import edits support Rust, Go, Python, TypeScript, JavaScript, C, C++, Swift and Java, not {rel}")
        })?;
        Ok(Self {
            text,
            language,
            mask: crate::caller_migration::mask::lexical_code_mask(text, language),
        })
    }

    /// The byte at `at` if it is code and no blank.
    pub fn code(&self, at: usize) -> Option<u8> {
        let byte = *self.text.as_bytes().get(at)?;
        (self.mask[at] && !byte.is_ascii_whitespace()).then_some(byte)
    }

    pub fn first_code(&self, from: usize, to: usize) -> Option<usize> {
        (from..to.min(self.text.len())).find(|at| self.code(*at).is_some())
    }

    pub fn last_code(&self, from: usize, to: usize) -> Option<usize> {
        (from..to.min(self.text.len()))
            .rev()
            .find(|at| self.code(*at).is_some())
    }

    /// The end of what is written last between `from` and `to`, comments aside. A string is no
    /// code, and a field can end with one.
    pub fn last_end(&self, from: usize, to: usize) -> Option<usize> {
        let last = self.last_code(from, to).map(|last| last + 1);
        let mut end = last;
        let mut at = last.unwrap_or(from);
        while let Some(start) = (at..to).find(|at| !self.mask[*at]) {
            at = (start..to).find(|at| self.mask[*at]).unwrap_or(to);
            let written = &self.text[start..at];
            if !written.starts_with("//") && !written.starts_with("/*") {
                end = Some(at);
            }
        }
        end
    }

    pub fn line_start(&self, at: usize) -> usize {
        self.text[..at].rfind('\n').map_or(0, |i| i + 1)
    }

    /// The newline that ends the line of `at`, or the end of the text.
    pub fn line_end(&self, at: usize) -> usize {
        self.text[at..]
            .find('\n')
            .map_or(self.text.len(), |i| at + i)
    }

    /// The start of the line after the one of `at`.
    pub fn next_line(&self, at: usize) -> usize {
        (self.line_end(at) + 1).min(self.text.len())
    }

    pub fn line(&self, start: usize) -> &'a str {
        self.text[start..self.line_end(start)].trim_end_matches('\r')
    }

    pub fn indent(&self, at: usize) -> &'a str {
        let line = self.line(self.line_start(at));
        &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
    }

    /// The bracket that closes the one at `open`.
    pub fn close_of(&self, open: usize) -> Option<usize> {
        let mut depth = 0usize;
        for at in open..self.text.len() {
            match self.code(at) {
                Some(b'(' | b'[' | b'{') => depth += 1,
                Some(b')' | b']' | b'}') => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        return Some(at);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// The bracket that opens what the one at `close` closes.
    pub fn open_of(&self, close: usize) -> Option<usize> {
        let mut depth = 0usize;
        for at in (0..=close).rev() {
            match self.code(at) {
                Some(b')' | b']' | b'}') => depth += 1,
                Some(b'(' | b'[' | b'{') => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        return Some(at);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// The end of the statement at `first`: past the brackets it opens, to its `;` or line end.
    pub fn statement_end(&self, first: usize) -> usize {
        let mut at = first;
        while at < self.text.len() {
            match self.code(at) {
                Some(b'(' | b'[' | b'{') => match self.close_of(at) {
                    Some(close) => at = close,
                    None => return self.text.len(),
                },
                Some(b';') => return at + 1,
                // A newline inside a string is not code. A Rust statement ends at its `;` alone.
                None if self.mask[at]
                    && self.text.as_bytes()[at] == b'\n'
                    && self.language != Language::Rust
                    && !self.text[..at].ends_with('\\') =>
                {
                    return at - usize::from(self.text[..at].ends_with('\r'));
                }
                _ => {}
            }
            at += 1;
        }
        at
    }

    /// One more level of indentation than `indent`: as the file's own lines do it.
    pub fn deeper(&self, indent: &str) -> String {
        let step = self
            .text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .find_map(|line| {
                let blanks = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
                match blanks.as_bytes().first() {
                    Some(b'\t') => Some("\t".to_string()),
                    // One space is the inside of a block comment.
                    Some(b' ') if blanks.len() > 1 => Some(" ".repeat(blanks.len().min(4))),
                    _ => None,
                }
            })
            .unwrap_or_else(|| match self.language {
                Language::Go => "\t".into(),
                Language::TypeScript | Language::JavaScript => "  ".into(),
                _ => "    ".into(),
            });
        format!("{indent}{step}")
    }
}

/// `text` with its common indentation replaced by `indent`, without blank lines around it.
/// Blank lines inside stay empty.
pub(super) fn reindent(text: &str, indent: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let lines: Vec<&str> = text
        .trim_end()
        .split('\n')
        .skip_while(|line| line.trim().is_empty())
        .collect();
    let common = lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start_matches([' ', '\t']).len())
        .min()
        .unwrap_or(0);
    lines
        .iter()
        .map(|line| {
            if line.trim().is_empty() {
                String::new()
            } else {
                format!("{indent}{}", &line[common..])
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}
