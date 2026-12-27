/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What an item needs, as the search for it gives it.

use std::ops::Range;

/// An import for the new module.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::move_item) struct Wanted {
    /// The name that it brings. A star has none.
    pub name: Option<String>,
    /// The path to import, `crate::a::helper` or `crate::a::helper as help`.
    pub path: String,
    /// `#[cfg(unix)]`
    pub conditions: Vec<String>,
    /// The import of the old module that it comes from.
    pub from: Option<usize>,
}

/// A name of which only the analyzer can tell whether it means the same in both modules.
#[derive(Debug)]
pub(in crate::move_item) struct Doubt {
    pub name: String,
    /// Where the item has it in the old file, and where the import of it is in the new one.
    pub places: (usize, usize),
}

#[derive(Debug, Default)]
pub(in crate::move_item) struct Needs {
    pub imports: Vec<Wanted>,
    /// What to write in the item, by its places in the text of the old file.
    pub edits: Vec<(Range<usize>, String)>,
    /// Why it cannot have what it needs.
    pub problems: Vec<String>,
    pub doubts: Vec<Doubt>,
    pub notes: Vec<String>,
    /// Those of the `imports` that only a call of a method shows, by their paths.
    pub by_method: Vec<String>,
    /// The imports of the old module by which it has its names, also when the new one has them too.
    pub went_by: Vec<String>,
    /// What can be such a trait. The compiler tells whether one is missing.
    pub traits: Vec<Wanted>,
    /// The macros that it has by their places in the crate.
    pub macros: Vec<String>,
    /// What it needs from the new module and cannot have there as it is.
    pub closed: Vec<Closed>,
    /// What it can mean by a name in tokens and cannot have either.
    pub guesses: Vec<(Wanted, Closed)>,
}

/// An item, a module or an import of the crate that the new module cannot name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::move_item) struct Closed {
    /// The module that has it.
    pub module: Vec<String>,
    pub name: String,
    pub kinds: u8,
    /// An import of another module shows it, so nobody has to name this one.
    pub is_shown: bool,
}
