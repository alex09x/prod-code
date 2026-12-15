/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

pub mod bench;
pub mod common;
pub mod dispatch;
pub mod exec;
pub mod exec_stdin;
pub mod ops;
pub mod provenance;
pub mod query;
pub mod refactor;

/// Stop a read-only listing when the pipe reader has all the rows it needs.
macro_rules! output_line {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        if let Err(error) = writeln!(std::io::stdout().lock(), $($arg)*) {
            if error.kind() == std::io::ErrorKind::BrokenPipe {
                return Ok(());
            }
            return Err(error.into());
        }
    }};
}
pub(crate) use output_line;

pub use bench::*;
pub use common::*;
pub use dispatch::*;
pub use exec::*;
pub use ops::*;
pub use query::*;
pub use refactor::*;
