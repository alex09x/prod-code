/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Moving a declaration into another module, with the imports that keep it compiling.
//!
//! The analyzer says where the symbol is declared and where it is used. This module decides
//! what the text should become — the item cut from one file and pasted into another, the `use`
//! statements rewritten, the qualified paths requalified, and the private fields opened that the code
//! left behind uses — and the whole change is type-checked in one overlay before a byte is written,
//! the same shape as [`crate::signature`] and [`crate::schema`].

mod arrive;
mod block;
mod budget;
mod callers;
mod check;
mod child;
mod clean;
mod execute;
mod fields;
mod globs;
mod imports;
mod inline;
mod item;
mod lints;
mod macros;
mod method;
mod module;
mod needs;
mod notes;
mod old_errors;
mod opened;
mod own_uses;
pub(crate) mod ownership;
mod plan;
mod preamble;
pub(crate) mod programs;
pub(crate) mod rust_syntax;
mod spare;
mod test_crate;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_cases;
#[cfg(test)]
mod tests_report;
#[cfg(test)]
mod tests_sequence;
mod types;
mod uses;
mod visibility;
mod whole;
mod world;

pub(crate) use budget::document_symbols;
pub(crate) use execute::ensure_named;
pub use execute::move_item;
pub use imports::{add_import, drop_import};
pub use item::{append_item, cut, span_at, with_doc_comment};
pub(crate) use module::{CargoTargetModule, cargo_target_module, declare_module_in};
pub use module::{declare_module, module_of, parent_module_file};
pub(crate) use needs::without_braces;
pub use types::{ModulePath, Move};
pub(crate) use visibility::with_crate_visibility;
