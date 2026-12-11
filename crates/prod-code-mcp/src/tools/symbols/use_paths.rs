/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The paths a Rust `use` tree names, one by one: `{inner::Other, sibling::Kind}` is the two
//! paths `inner::Other` and `sibling::Kind`, so a word is only ever read together with the
//! path it was written on.

/// One path a `use` statement imports.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct UsePath {
    pub segments: Vec<String>,
    /// `path as name`: the path is imported under another name.
    pub renamed: bool,
    /// `path::*`: the segments are the module whose items are all imported.
    pub glob: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Token {
    Ident(String),
    Sep,
    Open,
    Close,
    Comma,
    Star,
}

/// The paths of the body of a `use` statement (what follows `use`, before `;`).
pub(super) fn use_paths(statement: &str) -> Vec<UsePath> {
    let tokens = tokens(statement);
    let mut out = Vec::new();
    tree(&tokens, 0, &[], &mut out);
    out
}

fn tokens(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ':' => {
                if chars.peek() == Some(&':') {
                    chars.next();
                    out.push(Token::Sep);
                }
            }
            '{' => out.push(Token::Open),
            '}' => out.push(Token::Close),
            ',' => out.push(Token::Comma),
            '*' => out.push(Token::Star),
            c if c.is_alphanumeric() || c == '_' => {
                let mut word = c.to_string();
                while let Some(&next) = chars.peek() {
                    if !(next.is_alphanumeric() || next == '_') {
                        break;
                    }
                    word.push(next);
                    chars.next();
                }
                out.push(Token::Ident(word));
            }
            _ => {}
        }
    }
    out
}

/// Reads the comma-separated items from `at` until a `}` or the end, returns where it stopped.
fn tree(tokens: &[Token], mut at: usize, prefix: &[String], out: &mut Vec<UsePath>) -> usize {
    loop {
        let mut segments = prefix.to_vec();
        let (mut renamed, mut glob, mut nested) = (false, false, false);
        while at < tokens.len() {
            match &tokens[at] {
                Token::Sep => at += 1,
                Token::Ident(word) if word == "as" => {
                    renamed = true;
                    at += 2;
                    break;
                }
                Token::Ident(word) => {
                    segments.push(word.clone());
                    at += 1;
                }
                Token::Star => {
                    glob = true;
                    at += 1;
                    break;
                }
                Token::Open => {
                    nested = true;
                    at = tree(tokens, at + 1, &segments, out);
                    break;
                }
                Token::Comma | Token::Close => break,
            }
        }
        if !nested && segments.len() > prefix.len() {
            out.push(UsePath {
                segments,
                renamed,
                glob,
            });
        }
        match tokens.get(at) {
            Some(Token::Comma) => at += 1,
            Some(Token::Close) => return at + 1,
            _ => return at,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(statement: &str) -> Vec<(String, bool, bool)> {
        use_paths(statement)
            .into_iter()
            .map(|p| (p.segments.join("::"), p.renamed, p.glob))
            .collect()
    }

    #[test]
    fn a_use_tree_is_read_path_by_path() {
        assert_eq!(flat("inner::Kind"), [("inner::Kind".into(), false, false)]);
        assert_eq!(
            flat("{inner::Other, sibling::Kind}"),
            [
                ("inner::Other".into(), false, false),
                ("sibling::Kind".into(), false, false)
            ]
        );
        assert_eq!(
            flat("self::a::{B, c::{D as E, F}, g::*}"),
            [
                ("self::a::B".into(), false, false),
                ("self::a::c::D".into(), true, false),
                ("self::a::c::F".into(), false, false),
                ("self::a::g".into(), false, true),
            ]
        );
    }
}
