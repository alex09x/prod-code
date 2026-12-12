/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The lexical reader of [`super::name_sites`], for every language but Rust. It has no syntax
//! tree, so it rejects only what is plainly not a declaration: a name in a comment or a string,
//! and the shapes of a use (a call, the value of an assignment). Any other occurrence in live
//! code is left unjudged, and a position the index gives there stays as it is: a C prototype, a
//! class method, an enum member or a JSON key has no keyword to recognize it by.

use super::declared_at::declared_at;
use super::declared_kinds;
use super::name_sites::{Occurrence, Site};
use super::sources::find_identifier_on_line;
use crate::parameter_object::Language;
use crate::tools::references::across::{mask_executable_code, masked_code_string};
use std::path::Path;

/// Words that open the body of a type or of a namespace, where a name before `(` is a member.
const TYPE_WORDS: &[&str] = &[
    "class",
    "struct",
    "interface",
    "enum",
    "union",
    "trait",
    "impl",
    "protocol",
    "extension",
    "namespace",
    "module",
    "type",
    "declare",
    "object",
];

/// Words that open a block of statements.
const CODE_WORDS: &[&str] = &[
    "func", "function", "fn", "def", "fun", "if", "else", "for", "while", "switch", "do", "try",
    "catch", "finally", "select", "defer", "go", "loop", "match",
];

/// Words a declared name can follow, even after a `.` (`function M.name()`, `fun T.name()`).
const DECLARING_WORDS: &[&str] = &["func", "function", "fn", "def", "fun", "sub"];

/// Words whose operand is an expression.
const EXPRESSION_WORDS: &[&str] = &[
    "return", "await", "yield", "go", "defer", "new", "throw", "if", "while", "in", "not", "and",
    "or", "else", "typeof", "delete", "try",
];

fn words(text: &str) -> impl DoubleEndedIterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
}

pub(super) fn lexical_occurrences(text: &str, path: &Path, name: &str) -> Vec<Occurrence> {
    if name.is_empty() {
        return Vec::new();
    }
    let language = Language::of(path);
    // A file of no known language (JSON, YAML, Markdown, shell) has no comments or strings to
    // tell from code here: every mention of the name counts.
    let code = match language {
        Some(_) => masked_code_string(text, &mask_executable_code(text, path)),
        None => text.to_string(),
    };
    let code_rows: Vec<&str> = code.lines().collect();
    let mut found = Vec::new();
    for (line, row) in text.lines().enumerate() {
        if !row.contains(name) {
            continue;
        }
        let code_row = code_rows.get(line).copied().unwrap_or_default();
        let declared = declared_at(code_row, name)
            .and_then(|col| code_row.char_indices().nth(col).map(|(at, _)| at));
        let mut from = 0;
        while let Some(found_at) = find_identifier_on_line(&row[from..], name) {
            let at = from + found_at;
            from = at + name.len();
            let site = if declared == Some(at) {
                Site::Declaration
            } else if language.is_none() {
                Site::Unjudged
            } else if code_row.get(at..from) != Some(name) {
                // Blanked out: a comment or a string. Only a quoted key is still a name.
                if !is_quoted_key(row, code_row, at, from) {
                    continue;
                }
                Site::Unjudged
            } else if is_use(&code_rows, line, at, from, language) {
                continue;
            } else {
                Site::Unjudged
            };
            let kinds = match site {
                Site::Declaration => {
                    declared_kinds::after(code_row.get(..at).unwrap_or_default(), false)
                }
                _ => declared_kinds::ANY,
            };
            found.push(Occurrence {
                line,
                at,
                site,
                kinds,
                owner: None,
                free: false,
            });
        }
    }
    found
}

/// `"name":` or `'name':`, the key of an object literal in live code. The colon after the
/// closing quote must survive in `code_row` (comments and strings blanked), so a key written
/// inside a comment or inside a longer string is not one.
fn is_quoted_key(row: &str, code_row: &str, at: usize, end: usize) -> bool {
    let quote = row[..at].chars().next_back();
    if !(matches!(quote, Some('"' | '\'')) && row[end..].chars().next() == quote) {
        return false;
    }
    let rest = &row[end + 1..];
    let trimmed = rest.trim_start();
    let colon = end + 1 + (rest.len() - trimmed.len());
    trimmed.starts_with(':') && code_row.as_bytes().get(colon) == Some(&b':')
}

/// `after` without a leading list of type arguments (`<number>(1)` of `name<number>(1)`) when
/// a call's parenthesis follows it; `after` itself otherwise.
fn skip_type_arguments(after: &str) -> &str {
    if !after.starts_with('<') {
        return after;
    }
    let mut depth = 0usize;
    for (pos, c) in after.char_indices() {
        match c {
            '<' => depth += 1,
            '>' => {
                depth -= 1;
                if depth == 0 {
                    let rest = after[pos + 1..].trim_start();
                    return if rest.starts_with('(') { rest } else { after };
                }
            }
            c if c.is_alphanumeric() || " _,.[]|&:?{}='\"".contains(c) => {}
            _ => break,
        }
    }
    after
}

/// Whether the name at `at..end` of `rows[line]` (comments and strings blanked) is plainly
/// used, not declared: the value of an assignment or of a `return`, or a call. A call is a
/// member call (`x.name(`), an operand (`f(name(`, `!name(`, `await name(`), or a statement of
/// its own inside a block of statements.
fn is_use(rows: &[&str], line: usize, at: usize, end: usize, language: Option<Language>) -> bool {
    let row = rows[line];
    let before = row[..at].trim_end();
    let mut after = row[end..].trim_start();
    if matches!(language, Some(Language::JavaScript | Language::TypeScript)) {
        after = skip_type_arguments(after);
    }
    let last_word = words(before).next_back().unwrap_or_default();
    let after_word = |list: &[&str]| list.contains(&last_word) && before.ends_with(last_word);
    if before.ends_with('=') || after_word(&["return"]) {
        return true;
    }
    if !after.starts_with('(') {
        // A bare operand: an argument passed as a value (`consume(name)`, `f(a, name)`).
        return before.ends_with(['(', ','])
            && after.starts_with([')', ','])
            && enclosing_statement_block(rows, line, at) == Some(Block::Statements);
    }
    // Python introduces callable declarations with `def` or `class`, both handled
    // by declared_at. Every other name followed by an argument list is a use.
    if language == Some(Language::Python) {
        return true;
    }
    if matches!(language, Some(Language::JavaScript | Language::TypeScript))
        && before
            .strip_suffix('*')
            .is_some_and(|prefix| words(prefix).next_back() == Some("function"))
    {
        return false;
    }
    // In a statement body an operator followed by a name and arguments is an
    // expression, even on the same line as the enclosing function's declaration.
    // Outside such a body, e.g. in a C prototype, '*' may be part of a type.
    let statement_block = enclosing_statement_block(rows, line, at);
    if statement_block == Some(Block::Statements) {
        return true;
    }
    // A method without a declaration keyword starts at a member boundary.
    // Its prefix can contain modifiers (or a generator star), never an operand.
    let prefix = before
        .rsplit(['{', '}', ';', ','])
        .next()
        .unwrap_or("")
        .trim();
    match language {
        // A brace that opens neither statements nor a type body is a composite literal, whose
        // elements are expressions: `[]int{name()}` calls.
        Some(Language::Go) => {
            return statement_block.is_none()
                || !prefix.is_empty()
                || statement_block == Some(Block::Other);
        }
        Some(Language::JavaScript | Language::TypeScript) => {
            let modifiers = prefix
                .trim_end_matches('#')
                .trim_end()
                .trim_end_matches('*');
            let member = modifiers.split_whitespace().all(|word| {
                matches!(
                    word,
                    "async"
                        | "get"
                        | "set"
                        | "public"
                        | "private"
                        | "protected"
                        | "static"
                        | "abstract"
                        | "override"
                        | "readonly"
                        | "accessor"
                )
            });
            return statement_block.is_none() || !member;
        }
        _ => {}
    }
    if before.ends_with('.') || before.ends_with("->") {
        return !words(before).any(|word| DECLARING_WORDS.contains(&word));
    }
    before.ends_with(['(', ',', '!', '[', '+', '-', '|', '@']) || after_word(EXPRESSION_WORDS)
}

/// What the innermost open `{` opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    /// The body of a function or of an `if`, `for` or `try`.
    Statements,
    /// The body of a type or of a namespace.
    Type,
    /// Anything else: a literal, an initializer list.
    Other,
}

/// Words that continue a type header onto the next line (`class A extends\n  B {`).
const HEADER_WORDS: &[&str] = &["extends", "implements", "with", "where", "inherits"];

/// `head`, the text before a `{` found on `rows[row]`, with the lines above it that the header
/// goes on from, so a class header written over several lines is read whole.
fn header(rows: &[&str], mut row: usize, head: &str) -> String {
    let mut text = head.to_string();
    for _ in 0..8 {
        let Some(prev) = row.checked_sub(1).map(|index| rows[index].trim()) else {
            break;
        };
        let continued = !prev.is_empty()
            && !prev.ends_with(['{', '}', ';'])
            && (words(prev)
                .next_back()
                .is_some_and(|word| HEADER_WORDS.contains(&word))
                || words(&text)
                    .next()
                    .is_some_and(|word| HEADER_WORDS.contains(&word)));
        if !continued {
            break;
        }
        text = format!("{prev} {text}");
        row -= 1;
    }
    text
}

/// What the innermost `{` still open at byte `at` of `rows[line]` opens. None at the top level.
fn enclosing_statement_block(rows: &[&str], line: usize, at: usize) -> Option<Block> {
    let mut depth = 0usize;
    for index in (0..=line).rev() {
        let row = if index == line {
            &rows[index][..at]
        } else {
            rows[index]
        };
        for (pos, c) in row.char_indices().rev() {
            match c {
                '}' => depth += 1,
                '{' if depth > 0 => depth -= 1,
                '{' => {
                    // A brace on a line of its own belongs to the line above it.
                    let mut head = row[..pos]
                        .rsplit(['{', '}', ';'])
                        .next()
                        .unwrap_or("")
                        .trim();
                    let mut above = index;
                    while head.is_empty() && above > 0 {
                        above -= 1;
                        head = rows[above].trim();
                    }
                    let head = header(rows, above, head);
                    let head = head.as_str();
                    let typed = words(head).any(|word| TYPE_WORDS.contains(&word));
                    let statements = !typed
                        && (head.contains(')')
                            || head.contains("=>")
                            || words(head).any(|word| CODE_WORDS.contains(&word)));
                    return Some(match (statements, typed) {
                        (true, _) => Block::Statements,
                        (false, true) => Block::Type,
                        (false, false) => Block::Other,
                    });
                }
                _ => {}
            }
        }
    }
    None
}
