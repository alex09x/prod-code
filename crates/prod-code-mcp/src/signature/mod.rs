/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Change a function's parameter list, with every call site (roadmap 7.1.1).

pub mod borrow;
pub mod bounded;
pub mod call_sites;
pub mod change;
mod coverage;
pub mod effects;
pub mod modifiers;
mod other_names;
pub mod parse;
pub mod plan;
pub(crate) mod programs;
pub mod references;
pub mod render;
pub mod rewrite;
mod syntax;
mod token_proof;
mod twins;
pub mod types;
pub mod unchecked;
pub mod util;

#[cfg(test)]
mod tests;

pub use call_sites::*;
pub use change::*;
pub use effects::*;
pub use modifiers::*;
pub(crate) use other_names::{not_the_name, split_other_names};
pub use parse::*;
pub use plan::*;
pub use references::*;
pub use rewrite::*;
pub use types::*;
pub use util::*;
