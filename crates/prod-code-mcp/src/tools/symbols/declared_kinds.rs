/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Which symbol kinds a declaration can carry, read from the form that declares the name. An
//! indexed hit is not the declaration of the same name and of another kind that now stands on
//! its row: a function is not a struct, a method is not the field it returns (#2147).
//!
//! The check errs towards keeping a position. Only hit kinds that every server gives to one
//! family of forms are judged: `Variable` is the default of kind tables, a `Property` can be a
//! Python `def` and a `TypeParameter` a type alias, so a hit of such a kind fits any
//! declaration. A form whose kind differs between languages or servers fits any hit.

use ra_ap_syntax::SyntaxKind;
use std::path::Path;

const CALLABLE: &[&str] = &["Function", "Method", "Constructor"];
const TYPE: &[&str] = &["Struct", "Class", "Enum", "Interface"];
const MODULE: &[&str] = &["Module", "Namespace"];
/// A form that says nothing about the kind of what it declares.
pub(super) const ANY: &[&str] = &[];

/// The hit kinds a declaration form can contradict.
const JUDGED: &[&str] = &[
    "Function",
    "Method",
    "Constructor",
    "Struct",
    "Class",
    "Enum",
    "Interface",
    "Module",
    "Namespace",
    "Constant",
    "Field",
    "EnumMember",
];

/// Whether a hit of `kind` can be a declaration that carries one of `kinds`.
pub(super) fn can_be(kind: &str, kinds: &[&str]) -> bool {
    kinds.is_empty() || !JUDGED.contains(&kind) || kinds.contains(&kind)
}

/// Rust, by the node that owns the declared name. The kinds are the ones the Rust index and
/// rust-analyzer give each item: a type alias is listed as a class, a macro as a function.
pub(super) fn of_rust_item(owner: SyntaxKind) -> &'static [&'static str] {
    match owner {
        SyntaxKind::FN => CALLABLE,
        SyntaxKind::STRUCT | SyntaxKind::UNION => &["Struct", "Class"],
        SyntaxKind::ENUM => &["Enum"],
        SyntaxKind::TRAIT => &["Interface"],
        SyntaxKind::TYPE_ALIAS => TYPE,
        SyntaxKind::MODULE => MODULE,
        SyntaxKind::CONST | SyntaxKind::STATIC => &["Constant"],
        SyntaxKind::RECORD_FIELD => &["Field"],
        SyntaxKind::VARIANT => &["EnumMember"],
        SyntaxKind::MACRO_RULES | SyntaxKind::MACRO_DEF => &["Function"],
        _ => ANY,
    }
}

/// By the text `before` the declared name on its row: the word that introduces it, or a Go
/// method's receiver. `rust` is set for Rust tokens the parser gave no structure (the tokens
/// of a macro), where only Rust's own words are read. Outside Rust a `const` or a `let` can
/// hold a function or a class and a `type` can name a function type, so those words say
/// nothing there; nor does a form with no word at all (a field, a C prototype).
pub(super) fn after(before: &str, rust: bool) -> &'static [&'static str] {
    let before = before.trim_end();
    if !rust && before.ends_with(')') && before.trim_start().starts_with("func") {
        return CALLABLE;
    }
    let word = before
        .rsplit(|c: char| c.is_whitespace() || c == '(')
        .next()
        .unwrap_or_default();
    match word {
        "fn" => CALLABLE,
        "struct" | "union" | "enum" | "trait" => TYPE,
        "mod" => MODULE,
        "macro_rules!" => &["Function"],
        "const" | "static" if rust => &["Constant"],
        "type" if rust => TYPE,
        "func" | "def" if !rust => CALLABLE,
        // A JavaScript constructor function is listed as a class.
        "function" if !rust => &["Function", "Method", "Constructor", "Class"],
        "class" | "interface" | "protocol" | "actor" if !rust => TYPE,
        _ => ANY,
    }
}

/// Whether the declaration scan itself gives the 0-based `line` of `text`, the file at `path`,
/// the kind `kind`. A hit that scan read from the source (a file the index has not reached, a
/// dependency read from the build node) carries the scan's kind for its row, which is looser
/// than an index's: `const fn` is a constant to it.
pub(super) fn scanned_as(kind: &str, text: &str, path: &Path, line: usize) -> bool {
    use crate::tools::references::across::{mask_executable_code, masked_code_string};
    let code = masked_code_string(text, &mask_executable_code(text, path));
    let Some(row) = code.lines().nth(line) else {
        return false;
    };
    [true, false].iter().any(|in_container| {
        super::search::inferred_declaration_kind(row.trim(), *in_container) == kind
    })
}
