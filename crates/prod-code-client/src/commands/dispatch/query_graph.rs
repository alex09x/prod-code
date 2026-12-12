/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The whole-checkout analyses of the query group: dependencies, duplicates and structural
//! search.

use super::DispatchContext;
use crate::cli::QueryCommands as Commands;
use crate::workspace::find_workspace_root;
use anyhow::{Context, Result};
use std::env;

pub async fn dispatch_query_graph(cmd: Commands, cx: &DispatchContext<'_>) -> Result<()> {
    match cmd {
        Commands::Dependencies { scope, path, json } => {
            let cwd = env::current_dir().context("Failed to get current working directory")?;
            let root = find_workspace_root(&cwd).unwrap_or_else(|| cwd.clone());
            let mut args = serde_json::json!({
                "scope": scope,
            });
            if let Some(p) = path.as_ref() {
                args["path"] = serde_json::Value::String(p.to_string_lossy().into_owned());
            }
            if json {
                let dep_scope = match scope.as_str() {
                    "modules" => prod_code_mcp::dependencies::DependencyScope::Modules,
                    _ => prod_code_mcp::dependencies::DependencyScope::Crates,
                };
                let report = prod_code_mcp::dependencies::analyze_dependencies(
                    &root,
                    dep_scope,
                    path.as_deref(),
                )?;
                println!("{}", serde_json::to_string_pretty(&report)?);
                Ok(())
            } else {
                let result =
                    prod_code_mcp::tools::execute_tool(cx.remote, &root, "code_dependencies", args)
                        .await?;
                for content in &result.content {
                    let prod_code_mcp::protocol::McpContentItem::Text { text } = content;
                    println!("{text}");
                }
                if result.is_error {
                    std::process::exit(1);
                }
                Ok(())
            }
        }
        Commands::Duplicates {
            min_lines,
            parameterized,
            type3,
            max_groups,
            path,
            json,
        } => {
            let cwd = env::current_dir().context("Failed to get current working directory")?;
            let root = find_workspace_root(&cwd).unwrap_or_else(|| cwd.clone());
            let mut args = serde_json::json!({
                "min_lines": min_lines,
                "parameterized": parameterized,
                "type3": type3,
                "max_groups": max_groups,
            });
            if let Some(p) = path.as_ref() {
                args["path"] = serde_json::Value::String(p.to_string_lossy().into_owned());
            }
            if json {
                let options = prod_code_mcp::duplicates::DuplicateOptions {
                    min_lines,
                    parameterized,
                    type3,
                    max_groups,
                };
                let report =
                    prod_code_mcp::duplicates::find_duplicates(&root, path.as_deref(), options)?;
                println!("{}", serde_json::to_string_pretty(&report)?);
                Ok(())
            } else {
                let result = prod_code_mcp::tools::execute_tool(
                    cx.remote,
                    &root,
                    "code_find_duplicates",
                    args,
                )
                .await?;
                for content in &result.content {
                    let prod_code_mcp::protocol::McpContentItem::Text { text } = content;
                    println!("{text}");
                }
                if result.is_error {
                    std::process::exit(1);
                }
                Ok(())
            }
        }
        Commands::StructuralSearch {
            pattern,
            path,
            json,
        } => {
            let cwd = env::current_dir().context("Failed to get current working directory")?;
            let root = find_workspace_root(&cwd).unwrap_or_else(|| cwd.clone());
            let mut args = serde_json::json!({
                "pattern": pattern,
            });
            if let Some(p) = path.as_ref() {
                args["path"] = serde_json::Value::String(p.to_string_lossy().into_owned());
            }
            if json {
                let report = prod_code_mcp::codemod::run_structural_search(
                    &root,
                    &pattern,
                    path.as_deref(),
                )?;
                println!("{}", serde_json::to_string_pretty(&report)?);
                Ok(())
            } else {
                let result = prod_code_mcp::tools::execute_tool(
                    cx.remote,
                    &root,
                    "code_structural_search",
                    args,
                )
                .await?;
                for content in &result.content {
                    let prod_code_mcp::protocol::McpContentItem::Text { text } = content;
                    println!("{text}");
                }
                if result.is_error {
                    std::process::exit(1);
                }
                Ok(())
            }
        }
        _ => unreachable!(),
    }
}
