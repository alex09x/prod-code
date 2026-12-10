/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

pub mod args;
pub mod argv;
pub mod candidate;
pub mod commands;
pub mod drop_args;

pub use args::*;
pub use candidate::*;
pub use commands::*;
pub use drop_args::DropArgs;
