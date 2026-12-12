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
pub mod class_commands;
pub mod commands;
pub mod drop_args;
pub mod edit_commands;
pub mod member_commands;
pub mod ops_commands;
pub mod param_commands;
pub mod query_commands;
pub mod run_commands;

#[cfg(test)]
mod help_tests;

pub use args::*;
pub use candidate::*;
pub use class_commands::ClassCommands;
pub use commands::*;
pub use drop_args::DropArgs;
pub use edit_commands::EditCommands;
pub use member_commands::MemberCommands;
pub use ops_commands::OpsCommands;
pub use param_commands::ParamCommands;
pub use query_commands::QueryCommands;
pub use run_commands::RunCommands;
