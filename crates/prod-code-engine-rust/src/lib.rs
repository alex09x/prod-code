/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Rust workspace policy, shared target detection and source edit data.
pub mod config;
pub mod target_dir;
pub mod types;

pub use config::ProdCodeConfig;
pub use types::{FileMove, RefactorOutcome, RewrittenFile};
