/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The names in attributes.

use super::names::{Role, Walker};
use super::tokens::{paths, split, tokens};
use crate::move_item::world::{MACRO, TYPE, VALUE};
use ra_ap_syntax::{AstNode, SyntaxKind, SyntaxToken, T, ast};

/// The keys whose value can be a single name in a text: those of `serde`, and of others such as
/// `validator` and `derivative`.
const NAMING: &[&str] = &[
    "compare_with",
    "custom",
    "default",
    "deserialize_with",
    "format_with",
    "from",
    "function",
    "getter",
    "hash_with",
    "into",
    "parse_with",
    "remote",
    "schema_with",
    "serialize_with",
    "skip_serializing_if",
    "try_from",
    "with",
];

/// The keys whose value is a text for people or for a file, also when it looks like a path.
const TELLING: &[&str] = &[
    "about",
    "alias",
    "code",
    "display",
    "doc",
    "error",
    "expected",
    "feature",
    "help",
    "ignore",
    "label",
    "long_about",
    "message",
    "name",
    "note",
    "reason",
    "rename",
    "rename_all",
    "since",
    "suggestion",
    "tag",
    "text",
    "url",
    "value_name",
    "version",
];

/// `all(unix, feature = "net")`
pub(super) fn told(tokens: &[SyntaxToken]) -> String {
    let words = tokens.iter().map(|it| match it.text() {
        "," => ", ".to_string(),
        "=" => " = ".to_string(),
        it => it.to_string(),
    });
    words.collect()
}

/// The parts of a path in a text, `"crate::a::take"`.
fn written(text: &str) -> Option<Vec<String>> {
    let is_letter = |c: char| c.is_alphanumeric() || c == '_';
    let is_name = |it: &String| {
        let is_start = |c: char| c.is_alphabetic() || c == '_';
        it.starts_with(is_start) && it.chars().all(is_letter)
    };
    let inside = text.strip_prefix('"')?.strip_suffix('"')?;
    let parts: Vec<String> = inside.split("::").map(String::from).collect();
    parts.iter().all(is_name).then_some(parts)
}

impl Walker<'_> {
    /// `#[derive(Clone, serde::Serialize)]`, `#[tokio::main]`, `#[arg(default_value_t = PORT)]`.
    pub(super) fn attribute(&mut self, attribute: &ast::Attr) {
        let tokens = tokens(attribute.syntax());
        let open = tokens.iter().position(|it| it.kind() == T!['[']);
        if let Some(open) = open {
            self.meta(&tokens[open + 1..tokens.len().saturating_sub(1).max(open + 1)]);
        }
    }

    /// One attribute without its brackets.
    fn meta(&mut self, tokens: &[SyntaxToken]) {
        let Some(name) = paths(tokens).into_iter().next() else {
            return;
        };
        let inside = match tokens.get(name.end).map(|it| it.kind()) {
            Some(T!['(']) => &tokens[name.end + 1..tokens.len() - 1],
            _ => &tokens[name.end..],
        };
        let how = |role: Role| match role {
            Role::Plain => (MACRO, role),
            _ => (TYPE | VALUE, role),
        };
        match name.parts.join("::").as_str() {
            "cfg" | "doc" | "allow" | "expect" | "warn" | "deny" | "forbid" | "repr" => {}
            // The condition, and then what is there under it.
            "cfg_attr" => {
                let mut parts = split(inside).into_iter();
                let condition = parts.next().map(told).unwrap_or_default();
                self.conditions.push(format!("#[cfg({condition})]"));
                for one in parts.filter(|it| !it.is_empty()) {
                    self.meta(one);
                }
                self.conditions.pop();
            }
            "derive" => {
                for it in paths(inside) {
                    self.add((it.parts, it.places), it.is_global, how(Role::Plain));
                }
            }
            _ => {
                self.add((name.parts, name.places), name.is_global, how(Role::Plain));
                self.values(inside, how(Role::Tokens));
            }
        }
    }

    /// `PORT` of `value_t = PORT` and `port` of `default = "port"`. The word in front is none, and one
    /// that stands alone is one for the macro in most cases, unless it starts as `LIMIT` does.
    fn values(&mut self, tokens: &[SyntaxToken], how: (u8, Role)) {
        for it in paths(tokens) {
            let is_value = tokens[..it.start]
                .last()
                .is_some_and(|it| it.kind() == T![=]);
            let is_large = it.parts[0].starts_with(char::is_uppercase);
            if is_value || is_large || it.parts.len() > 1 {
                self.add((it.parts, it.places), it.is_global, how);
            }
        }
        for (index, text) in tokens.iter().enumerate() {
            if text.kind() != SyntaxKind::STRING {
                continue;
            }
            let Some(parts) = written(text.text()) else {
                continue;
            };
            // `with = "a::write"`. One that stands alone is a path when it says so.
            let is_value = index > 1 && tokens[index - 1].kind() == T![=];
            let key = if is_value {
                tokens[index - 2].text()
            } else {
                ""
            };
            let is_whole = matches!(parts[0].as_str(), "crate" | "self" | "super");
            let is_told = TELLING.contains(&key) || (!is_value && !is_whole);
            if is_told || (parts.len() == 1 && !NAMING.contains(&key)) {
                continue;
            }
            let mut at = usize::from(text.text_range().start()) + 1;
            let mut places = Vec::new();
            for part in &parts {
                places.push(at);
                at += part.len() + 2;
            }
            self.add((parts, places), false, (TYPE | VALUE, Role::Text));
        }
    }
}
