/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The names that every module has.

use crate::move_item::world::MACRO;
use ra_ap_syntax::Edition;

/// Those of the prelude, and the types of the language.
const KNOWN: &[&str] = &[
    "AsMut",
    "AsRef",
    "AsyncFn",
    "AsyncFnMut",
    "AsyncFnOnce",
    "Box",
    "Clone",
    "Copy",
    "Default",
    "DoubleEndedIterator",
    "Drop",
    "Eq",
    "Err",
    "ExactSizeIterator",
    "Extend",
    "Fn",
    "FnMut",
    "FnOnce",
    "From",
    "FromIterator",
    "Future",
    "Into",
    "IntoFuture",
    "IntoIterator",
    "Iterator",
    "None",
    "Ok",
    "Option",
    "Ord",
    "PartialEq",
    "PartialOrd",
    "Result",
    "Send",
    "Sized",
    "Some",
    "String",
    "Sync",
    "ToOwned",
    "ToString",
    "TryFrom",
    "TryInto",
    "Unpin",
    "Vec",
    "align_of",
    "align_of_val",
    "alloc",
    "bool",
    "char",
    "core",
    "drop",
    "f128",
    "f16",
    "f32",
    "f64",
    "i128",
    "i16",
    "i32",
    "i64",
    "i8",
    "isize",
    "size_of",
    "size_of_val",
    "std",
    "str",
    "u128",
    "u16",
    "u32",
    "u64",
    "u8",
    "usize",
];

/// The macros of the language and of its prelude.
const MACROS: &[&str] = &[
    "assert",
    "assert_eq",
    "assert_ne",
    "cfg",
    "column",
    "compile_error",
    "concat",
    "dbg",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "env",
    "eprint",
    "eprintln",
    "file",
    "format",
    "format_args",
    "include",
    "include_bytes",
    "include_str",
    "line",
    "matches",
    "module_path",
    "option_env",
    "panic",
    "print",
    "println",
    "stringify",
    "thread_local",
    "todo",
    "try",
    "unimplemented",
    "unreachable",
    "vec",
    "write",
    "writeln",
];

/// Whether every module has something of these `kinds` by the name.
pub(in crate::move_item) fn is_in_all(name: &str, kinds: u8) -> bool {
    match kinds {
        MACRO => MACROS.binary_search(&name).is_ok(),
        _ => is_known(name),
    }
}

pub(in crate::move_item) fn is_known(name: &str) -> bool {
    KNOWN.binary_search(&name).is_ok()
}

/// Whether the prelude of a crate has what is known by the name. The older editions have less of it,
/// and so have crates without `std`.
pub(super) fn is_in_prelude(
    name: &str,
    edition: Edition,
    is_without_std: impl Fn() -> bool,
) -> bool {
    match name {
        "Future" | "IntoFuture" => edition >= Edition::Edition2024,
        "FromIterator" | "TryFrom" | "TryInto" => edition >= Edition::Edition2021,
        "Box" | "String" | "ToOwned" | "ToString" | "Vec" => !is_without_std(),
        _ => is_known(name),
    }
}

/// Where the standard library has them. `Debug` and `Hash` are there as derives only.
const PLACES: &[(&str, &str)] = &[
    ("borrow", "ToOwned"),
    ("boxed", "Box"),
    ("clone", "Clone"),
    ("cmp", "Eq Ord PartialEq PartialOrd"),
    ("convert", "AsMut AsRef From Into TryFrom TryInto"),
    ("default", "Default"),
    ("fmt", "Debug"),
    ("future", "Future IntoFuture"),
    ("hash", "Hash"),
    (
        "iter",
        "DoubleEndedIterator ExactSizeIterator Extend FromIterator IntoIterator Iterator",
    ),
    ("marker", "Copy Send Sized Sync Unpin"),
    ("mem", "align_of align_of_val drop size_of size_of_val"),
    ("ops", "AsyncFn AsyncFnMut AsyncFnOnce Drop Fn FnMut FnOnce"),
    ("option", "None Option Some"),
    ("result", "Err Ok Result"),
    ("string", "String ToString"),
    ("vec", "Vec"),
];

/// The types of the language. A module of the standard library is called like some of them.
const TYPES: &[&str] = &[
    "bool", "char", "f128", "f16", "f32", "f64", "i128", "i16", "i32", "i64", "i8", "isize", "str",
    "u128", "u16", "u32", "u64", "u8", "usize",
];

pub(super) fn is_of_language(name: &str) -> bool {
    TYPES.contains(&name)
}

/// `std::result::Result` for `Result`.
pub(super) fn path_of(name: &str) -> Option<String> {
    let mut places = PLACES.iter();
    let place = places.find(|(_, names)| names.split(' ').any(|it| it == name));
    place.map(|(module, _)| format!("std::{module}::{name}"))
}

/// Whether `key` is what every module has by `name`: `::std::fmt::Debug` for a derive.
pub(super) fn is_the_known(name: &str, key: &str) -> bool {
    path_of(name).is_some_and(|it| key.strip_prefix("::") == Some(it.as_str()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_names_are_in_order() {
        assert!(super::KNOWN.is_sorted());
    }

    #[test]
    fn an_import_can_bring_what_is_there_anyway() {
        assert!(super::is_the_known("Debug", "::std::fmt::Debug"));
        assert!(super::is_the_known("String", "::std::string::String"));
        assert!(!super::is_the_known("Result", "::std::io::Result"));
        assert!(!super::is_the_known("Shop", "::std::fmt::Shop"));
    }
}
