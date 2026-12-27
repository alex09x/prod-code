/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Moves in JavaScript and TypeScript. They go by the syntax tree, and the files of the checkout are
//! held against each other before and after: in JavaScript nobody else tells that an import has
//! nothing to import any more.

mod alike;
mod circle;
mod clause;
mod docs;
mod files;
mod follow;
mod globals;
mod graph;
mod item;
mod linked;
mod loading;
mod markup;
mod meaning;
mod module;
mod moments;
mod neighbours;
mod new_file;
mod old_file;
mod packages;
mod parallel;
mod paths;
mod place;
mod plan;
mod read;
mod rewrite;
mod settings;
mod steps;
mod view;
mod whole;
mod words;

#[cfg(test)]
mod tests;

pub(super) use place::{Kind, Wanted, with_import};
pub(super) use plan::plan;
pub(crate) use read::is_at_top;
