/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Remote command execution: sync the checkout, then run a command inside its server copy and
//! stream the output back. Shared by the CLI (`prod-code exec`) and the MCP tool `code_exec`.

mod admission;
mod destination;
mod layout;
mod limits;
pub mod platform;
mod progress;
pub mod runner;
mod silence;
mod system_libs;
pub mod types;
mod writeback;

#[cfg(test)]
mod admission_tests;
#[cfg(test)]
mod moved_run_tests;
#[cfg(test)]
mod progress_tests;
#[cfg(test)]
mod runner_tests;
#[cfg(test)]
mod stale_mirror_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod upload_tests;

pub(crate) use destination::root_of_last_command;
pub use destination::{Destination, last_exec_node, pull_node, pull_node_with, remember_exec_node};
pub use layout::layout_only;
pub use limits::{IDLE_TIMEOUT, IdleOutcome, TimeLimits};
pub use platform::{platform_warning, subdir_of};
pub use runner::{run_polyglot_remote, run_remote, run_remote_rooted};
pub use silence::silent_timeout_hint;
pub use system_libs::{missing_system_libraries, missing_system_libraries_hint};
pub use types::{Executor, PolyglotRemoteOutcome, RemoteOutcome, TailBuffer};
