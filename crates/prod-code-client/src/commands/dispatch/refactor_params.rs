/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::DispatchContext;
use crate::cli::ParamCommands as Commands;
use crate::commands::refactor::*;
use anyhow::Result;

pub async fn dispatch_refactor_params(cmd: Commands, cx: &DispatchContext<'_>) -> Result<()> {
    match cmd {
        Commands::EncapsulateField {
            symbol,
            line,
            character,
            path,
            field,
            class,
            by_value,
            verify,
            apply,
            force,
        } => {
            run_encapsulate_field_cli(
                cx.remote, symbol, line, character, path, field, class, by_value, verify, apply,
                force,
            )
            .await
        }
        Commands::ExtractParameter {
            file,
            line,
            character,
            to,
            name,
            ty,
            replace_all,
            verify,
            apply,
            force,
        } => {
            run_extract_parameter_cli(
                cx.remote,
                &file,
                line,
                character,
                &to,
                name,
                ty,
                replace_all,
                verify,
                apply,
                force,
            )
            .await
        }
        Commands::ParameterObject {
            symbol,
            params,
            name,
            binding,
            path,
            verify,
            apply,
            force,
        } => {
            run_parameter_object_cli(
                cx.remote, symbol, params, name, binding, path, verify, apply, force,
            )
            .await
        }
    }
}
