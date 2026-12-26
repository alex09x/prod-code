/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The mask of Rust text by Rust's own lexer. It tells `'"'` from the start of a string and knows
//! where `r#"..."#` ends. Taken for a quote, the first of these turned code and strings around for
//! the rest of the file, and the functions behind it were not found.

use ra_ap_rustc_lexer::{Cursor, FrontmatterAllowed, LiteralKind, TokenKind};

/// Strings are no code, with their quotes. Of a character only what stands between the quotes is
/// not, so that an expression that ends with one ends in code.
pub(super) fn code_mask(text: &str) -> Vec<bool> {
    let mut code = vec![true; text.len()];
    let mut start = 0;
    while start < text.len() {
        let token = Cursor::new(&text[start..], FrontmatterAllowed::No).advance_token();
        // Before Rust 2024 `#"` is no token, and a macro can have a `#` in front of a string.
        let is_guard = token.kind == TokenKind::GuardedStrPrefix;
        let end = start + if is_guard { 1 } else { token.len as usize };
        let written = &text[start..end];
        let without = match token.kind {
            TokenKind::LineComment { .. } | TokenKind::BlockComment { .. } => 0..written.len(),
            TokenKind::Literal { kind, .. } => match kind {
                LiteralKind::Int { .. } | LiteralKind::Float { .. } => 0..0,
                LiteralKind::Char { .. } | LiteralKind::Byte { .. } => {
                    let quotes = between(written, '\'');
                    quotes.start + 1..quotes.end.max(quotes.start + 2) - 1
                }
                _ => between(written, '"'),
            },
            _ => 0..0,
        };
        code[start + without.start..start + without.end].fill(false);
        start = end;
    }
    code
}

/// The range of `literal` from its first `quote` to its last one, with both.
fn between(literal: &str, quote: char) -> std::ops::Range<usize> {
    let first = literal.find(quote).unwrap_or(0);
    let last = literal.rfind(quote).filter(|last| *last > first);
    first..last.map_or(literal.len(), |last| last + 1)
}

#[cfg(test)]
mod tests {
    use super::super::lexical_code_mask;
    use crate::parameter_object::Language;

    #[test]
    fn quotes_in_characters_and_raw_strings_open_no_string() {
        let text = concat!(
            "const QUOTES: [char; 2] = ['\"', '\\''];\n",
            "const RAW: &str = r#\"fn no() { \"quoted\" }\"#;\n",
            "// \" fn neither() {}\n",
            "/* /* \" */ */ fn yes<'a>(x: &'a str) -> u8 { b'\"' + 0x1f }\n",
            "fn last() { html!(h1 #\"id\" { \"{yes}\" }) }\n",
            "fn end() -> u8 { b'}' }\n",
        );
        let mask = lexical_code_mask(text, Language::Rust);
        let code: String = text
            .char_indices()
            .map(|(at, c)| if mask[at] || c == '\n' { c } else { '.' })
            .collect();
        let lines: Vec<&str> = code.lines().collect();
        assert_eq!(lines[0], "const QUOTES: [char; 2] = ['.', '..'];");
        assert!(lines[1].starts_with("const RAW: &str = r#...") && lines[1].ends_with("...#;"));
        assert_eq!(lines[2].trim_matches('.'), "");
        let expected = " fn yes<'a>(x: &'a str) -> u8 { b'.' + 0x1f }";
        assert_eq!(lines[3].trim_start_matches('.'), expected);
        assert_eq!(lines[4], "fn last() { html!(h1 #.... { ....... }) }");
        assert_eq!(lines[5], "fn end() -> u8 { b'.' }");
    }
}
