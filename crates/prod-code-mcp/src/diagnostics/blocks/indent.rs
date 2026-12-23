/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The blocks of Python, where indentation makes them.

use super::Header;

/// A statement that the lines indented below it belong to.
struct Statement {
    indent: usize,
    path: String,
    header: Header,
}

impl Statement {
    fn inside(&self) -> String {
        format!("{}/{}", self.path, self.header.label())
    }
}

/// What a line that begins inside a statement continues.
#[derive(Default)]
struct Open {
    brackets: Vec<char>,
    string: Option<&'static str>,
    backslash: bool,
}

impl Open {
    fn is_open(&self) -> bool {
        !self.brackets.is_empty() || self.string.is_some() || self.backslash
    }
}

pub(super) fn paths(text: &str) -> Option<Vec<String>> {
    let mut paths = Vec::new();
    let mut statements: Vec<Statement> = Vec::new();
    let mut open = Open::default();
    for line in text.split('\n') {
        if open.is_open() {
            paths.push(statements.last().map(Statement::inside).unwrap_or_default());
        } else {
            let code = line.trim_start();
            let indent = width(&line[..line.len() - code.len()]);
            if code.is_empty() || code.starts_with('#') {
                let around = statements.iter().rev().find(|s| s.indent < indent);
                paths.push(around.map(Statement::inside).unwrap_or_default());
                continue;
            }
            while statements.last().is_some_and(|s| s.indent >= indent) {
                statements.pop();
            }
            let path = statements.last().map(Statement::inside).unwrap_or_default();
            paths.push(path.clone());
            statements.push(Statement {
                indent,
                path,
                header: Header::default(),
            });
        }
        scan(line, &mut open, &mut statements.last_mut()?.header)?;
    }
    (!open.is_open()).then_some(paths)
}

/// The column that leading spaces and tabs reach. A tab goes to the next multiple of eight.
fn width(leading: &str) -> usize {
    leading.chars().fold(0, |at, ch| match ch {
        '\t' => (at / 8 + 1) * 8,
        _ => at + 1,
    })
}

/// Reads one line of a statement. `None` when its strings or brackets do not match.
fn scan(line: &str, open: &mut Open, header: &mut Header) -> Option<()> {
    open.backslash = false;
    let mut rest = line;
    let mut after_word = false;
    loop {
        if let Some(quotes) = open.string {
            let Some(end) = closing(rest, quotes) else {
                return Some(());
            };
            open.string = None;
            rest = &rest[end..];
            after_word = false;
        }
        let Some(ch) = rest.chars().next() else {
            return Some(());
        };
        let mut next = ch.len_utf8();
        let followed_word = std::mem::take(&mut after_word);
        match ch {
            '#' => return Some(()),
            '"' | '\'' => {
                let triple = if ch == '"' { "\"\"\"" } else { "'''" };
                if rest.starts_with(triple) {
                    open.string = Some(triple);
                    next = 3;
                } else {
                    next = 1 + closing(&rest[1..], &triple[..1])?;
                }
            }
            '(' | '[' | '{' => {
                if ch == '(' && followed_word && open.brackets.is_empty() {
                    header.call();
                }
                open.brackets.push(ch);
            }
            ')' | ']' | '}' => {
                let opened = open.brackets.pop()?;
                if !matches!((opened, ch), ('(', ')') | ('[', ']') | ('{', '}')) {
                    return None;
                }
            }
            '\\' if rest.trim_end() == "\\" => open.backslash = true,
            _ if ch == '_' || ch.is_alphanumeric() => {
                next = rest
                    .find(|c: char| c != '_' && !c.is_alphanumeric())
                    .unwrap_or(rest.len());
                if open.brackets.is_empty() && !ch.is_numeric() {
                    header.word(&rest[..next]);
                    after_word = true;
                }
            }
            _ => {}
        }
        rest = &rest[next..];
    }
}

/// The offset after the closing `quotes`, with escaped characters skipped.
fn closing(text: &str, quotes: &str) -> Option<usize> {
    let mut chars = text.char_indices();
    while let Some((at, ch)) = chars.next() {
        if ch == '\\' {
            chars.next();
        } else if text[at..].starts_with(quotes) {
            return Some(at + quotes.len());
        }
    }
    None
}
