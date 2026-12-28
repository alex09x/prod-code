/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

mod baseline;
pub mod batch;
mod budget;
mod created_modules;
mod engine;
mod leads;
mod moved;
mod progress;
pub mod single;
mod uncompiled;
mod unreached;

#[cfg(test)]
mod baseline_tests;
#[cfg(test)]
mod progress_tests;
#[cfg(test)]
mod tests;

pub use batch::*;
pub(crate) use leads::relinked;
pub(crate) use moved::{NOT_LOOKED_FOR, places_left_behind};
pub use progress::ValidationProgress;
pub use single::*;
pub(crate) use uncompiled::says_no_crate;
