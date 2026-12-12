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
