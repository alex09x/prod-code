/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The subcommands of the client, one flattened enum per command group.

use super::class_commands::ClassCommands;
use super::edit_commands::EditCommands;
use super::member_commands::MemberCommands;
use super::ops_commands::OpsCommands;
use super::param_commands::ParamCommands;
use super::query_commands::QueryCommands;
use super::run_commands::RunCommands;
use clap::Subcommand;

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Process, cluster and maintenance commands.
    #[command(flatten)]
    Ops(OpsCommands),
    /// Navigation and analysis commands.
    #[command(flatten)]
    Query(QueryCommands),
    /// Build, test and validation commands run on the node.
    #[command(flatten)]
    Run(RunCommands),
    /// Symbol-level refactoring and code action commands.
    #[command(flatten)]
    Edit(EditCommands),
    /// Field and parameter refactoring commands.
    #[command(flatten)]
    Params(ParamCommands),
    /// Class-level refactoring commands.
    #[command(flatten)]
    Class(ClassCommands),
    /// Member and hierarchy refactoring commands.
    #[command(flatten)]
    Members(MemberCommands),
}

/// What `prod-code exec` exits with when it has no exit code of the command to pass on. GNU
/// `env` and `docker run` use the same code when they fail themselves (#2398).
const EXEC_WITHOUT_RESULT: i32 = 125;

/// What the client exits with when it fails before `command` gave a result.
pub fn failure_code(command: Option<&Commands>) -> i32 {
    match command {
        Some(Commands::Run(RunCommands::Exec { .. })) => EXEC_WITHOUT_RESULT,
        _ => 1,
    }
}
