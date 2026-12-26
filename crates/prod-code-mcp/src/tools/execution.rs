/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use anyhow::{Context, Result};
use std::net::SocketAddr;
use std::path::Path;

use super::dispatch_tool_with;
use super::inspection_handlers::with_indexing_notes;
use super::references::references_across;
use super::schemas::SYMBOL_ADDRESSABLE;
pub(crate) use super::workspace_writer::workspace_mutation_lock;
use crate::heap::on_heap;
use crate::protocol::McpToolCallResult;

mod budgets;
mod compile_database;
use super::definition::html_fallback;
mod confinement;
mod context;
#[cfg(test)]
mod issue_1811_tests;
#[cfg(test)]
mod issue_1814_tests;
mod locks;
mod nested;
pub(crate) use self::budgets::navigation_deadline;
pub use self::nested::worktree_note;
mod positions;
mod symbol_resolution;
use self::budgets::{
    DefinitionBudget, definition_budget, definition_busy_message,
    definition_subrequest_timeout_message, is_timeout_error, references_budget,
    references_busy_message, references_subrequest_timeout_message,
};
pub(crate) use self::context::{PATH_HINT_KEYS, routed_path};
pub use self::context::{resolve_workspace_root, select_checkout};
use positions::validate_position_arguments;
use symbol_resolution::{
    SymbolResolution, is_multi_candidate_navigation_tool, resolve_symbol_args,
};

pub(crate) fn checked_position_argument(value: &serde_json::Value, name: &str) -> Result<u32> {
    value
        .as_u64()
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value > 0)
        .with_context(|| {
            format!(
                "'{name}' must be a one-based coordinate in 1..={}",
                u32::MAX
            )
        })
}
/// Returns `true` when `tool_name` with `args` is guaranteed not to mutate workspace files on
/// disk and can safely execute concurrently with other read-only tool calls.
pub(crate) fn is_read_only_tool(tool_name: &str, args: &serde_json::Value) -> bool {
    match tool_name {
        "code_workflow" => args.get("apply").is_none_or(|value| value == false),
        "code_definition"
        | "code_references"
        | "code_callers"
        | "code_callees"
        | "code_implementations"
        | "code_supertypes"
        | "code_hover"
        | "code_type_at"
        | "code_outline"
        | "code_symbols"
        | "code_source"
        | "code_search"
        | "code_grep"
        | "code_slice"
        | "code_impact"
        | "code_diagnostics"
        | "code_validate_edit"
        | "code_validate_edits"
        | "code_assists"
        | "code_dead_code"
        | "code_dependencies"
        | "code_find_duplicates"
        | "code_structural_search"
        | "code_propose_expression"
        | "code_status"
        | "code_report_issue"
        | "code_test"
        | "code_benchmarks"
        | "code_coverage"
        | "code_diagnose_failure" => true,
        "code_shadow_run" => args.get("apply").and_then(|v| v.as_bool()) != Some(true),
        "code_pull" => args.get("list").and_then(|v| v.as_bool()) == Some(true),
        "code_check" | "code_lint" => args.get("fix").and_then(|v| v.as_bool()) != Some(true),
        _ => false,
    }
}

/// A `verify` mode is `compile` or absent. A typo such as `compiler` used to read as "no
/// compiler gate" and let an apply write unchecked (#1453); it is refused before planning.
/// `code_generate_fixture` takes a boolean `verify`, which is left to its handler.
fn validate_verify_mode(args: &serde_json::Value) -> Result<()> {
    match args.get("verify") {
        Some(serde_json::Value::String(mode)) if mode != "compile" => anyhow::bail!(
            "`verify: {mode:?}` is not a verification mode: the only one is \"compile\"; omit \
             `verify` for the analyzer check alone. Nothing was planned or written"
        ),
        _ => Ok(()),
    }
}

/// Execute an MCP tool call against the remote gateway. Keep dispatch state on the heap so
/// callers can compose many tool calls without growing their own future by every dispatch.
pub fn execute_tool<'a>(
    remote: SocketAddr,
    workspace_root: &'a Path,
    tool_name: &'a str,
    args: serde_json::Value,
) -> impl std::future::Future<Output = Result<McpToolCallResult>> + Send + 'a {
    execute_tool_with(
        crate::cluster::PlacementStore::user(),
        remote,
        workspace_root,
        tool_name,
        args,
    )
}

/// [`execute_tool`] remembering and reading the node of a checkout's last command in `placement`
/// instead of the user's own store.
pub fn execute_tool_with<'a>(
    placement: crate::cluster::PlacementStore,
    remote: SocketAddr,
    workspace_root: &'a Path,
    tool_name: &'a str,
    args: serde_json::Value,
) -> impl std::future::Future<Output = Result<McpToolCallResult>> + Send + 'a {
    execute_tool_at_with(
        placement,
        remote,
        workspace_root,
        tool_name,
        args,
        tokio::time::Instant::now(),
    )
}

/// [`execute_tool`] for a request read at `received`: a navigation budget counts from then, so
/// time spent before this call, such as a failed first attempt, is not given back (#1814).
pub fn execute_tool_at<'a>(
    remote: SocketAddr,
    workspace_root: &'a Path,
    tool_name: &'a str,
    args: serde_json::Value,
    received: tokio::time::Instant,
) -> impl std::future::Future<Output = Result<McpToolCallResult>> + Send + 'a {
    execute_tool_at_with(
        crate::cluster::PlacementStore::user(),
        remote,
        workspace_root,
        tool_name,
        args,
        received,
    )
}

/// [`execute_tool_at`] over the given placement store.
pub fn execute_tool_at_with<'a>(
    placement: crate::cluster::PlacementStore,
    remote: SocketAddr,
    workspace_root: &'a Path,
    tool_name: &'a str,
    args: serde_json::Value,
    received: tokio::time::Instant,
) -> impl std::future::Future<Output = Result<McpToolCallResult>> + Send + 'a {
    let configured_workspace_root = workspace_root.to_path_buf();
    let budget = definition_budget(tool_name, &args, received);
    let reference_budget = references_budget(tool_name, &args, received);
    Box::pin(async move {
        if tool_name == "code_workflow" {
            // Each nested operation acquires its own locks. Holding an outer workspace
            // lock while calling back into execute_tool would deadlock writers.
            return super::workflow::call(placement, remote, configured_workspace_root, args).await;
        }
        let fallback = html_fallback::request(tool_name, &args);
        // For the C/C++ note: the checkout the call selects, by the arguments it came with.
        let selection_args = args.clone();
        let selected_root = || {
            let mut selecting = selection_args.clone();
            resolve_workspace_root(&configured_workspace_root, tool_name, &mut selecting)
                .unwrap_or_else(|_| configured_workspace_root.clone())
        };
        let run = execute_tool_inner(
            placement,
            remote,
            &configured_workspace_root,
            tool_name,
            args,
            reference_budget,
        );
        let run = html_fallback::with_fallback(workspace_root, fallback, run);
        match budget {
            Some(budget) => {
                let sync_stage = crate::sync::types::SyncStageTracker::new();
                let tracked =
                    crate::sync::types::scope_sync_stage(std::sync::Arc::clone(&sync_stage), run);
                let outcome = match tokio::time::timeout_at(budget.deadline, tracked).await {
                    Ok(Ok(result)) => Ok(result),
                    Ok(Err(error)) if is_timeout_error(&error) => Ok(McpToolCallResult::error(
                        definition_subrequest_timeout_message(budget, &error),
                    )),
                    Ok(Err(error)) => Err(error),
                    Err(_) => Ok(McpToolCallResult::error(definition_busy_message(
                        budget,
                        sync_stage.get(),
                    ))),
                };
                // A C/C++ checkout clangd can index nothing of is told so, after a lookup by
                // name that ran out of time or found nothing (#2047).
                compile_database::annotate(tool_name, selected_root, outcome)
            }
            None => {
                let outcome = run.await;
                compile_database::annotate(tool_name, selected_root, outcome)
            }
        }
    })
}

fn execute_tool_inner<'a>(
    placement: crate::cluster::PlacementStore,
    remote: SocketAddr,
    configured_workspace_root: &'a Path,
    tool_name: &'a str,
    args: serde_json::Value,
    reference_budget: Option<DefinitionBudget>,
) -> impl std::future::Future<Output = Result<McpToolCallResult>> + Send + 'a {
    Box::pin(async move {
        let mut args = args;
        let workspace_root =
            resolve_workspace_root(configured_workspace_root, tool_name, &mut args)?;
        // The selected checkout's own node pin governs the whole call, its routing, sessions,
        // commands and verification included (#1793). It is scoped to this call's task: a
        // concurrent call on another checkout keeps its own.
        let (policy, remote) = crate::cluster::place_call(&workspace_root, remote)?;
        crate::cluster::with_root_policy(
            &workspace_root,
            policy,
            execute_selected(
                placement,
                remote,
                &workspace_root,
                tool_name,
                args,
                reference_budget,
            ),
        )
        .await
    })
}

/// [`execute_tool_inner`] once the call's checkout is selected and its policy scoped.
fn execute_selected<'a>(
    placement: crate::cluster::PlacementStore,
    remote: SocketAddr,
    workspace_root: &'a Path,
    tool_name: &'a str,
    args: serde_json::Value,
    reference_budget: Option<DefinitionBudget>,
) -> impl std::future::Future<Output = Result<McpToolCallResult>> + Send + 'a {
    Box::pin(crate::session::with_own_notes(async move {
        let mut reference_budget = reference_budget;
        // Invalid explicit positions are refused before symbol lookup, routing or any write.
        validate_position_arguments(tool_name, &args)?;
        validate_verify_mode(&args)?;
        let mut args = args;
        if SYMBOL_ADDRESSABLE.contains(&tool_name) {
            let batch_symbols = super::batch::extract_batch_symbols(&args);
            if batch_symbols.len() > 1 && is_multi_candidate_navigation_tool(tool_name) {
                return on_heap(|| {
                    super::batch::execute_batch_symbols(
                        remote,
                        workspace_root,
                        tool_name,
                        args,
                        &batch_symbols,
                    )
                })
                .await;
            } else if batch_symbols.len() == 1
                && args.get("symbol").and_then(|v| v.as_str()).is_none()
            {
                if let Some(obj) = args.as_object_mut() {
                    obj.remove("symbols");
                    obj.insert(
                        "symbol".into(),
                        serde_json::Value::String(batch_symbols[0].clone()),
                    );
                }
            }
        }
        if tool_name == "code_references"
            && let Some(dirs) = args.get("also_in").and_then(|v| v.as_array())
            && !dirs.is_empty()
        {
            let dirs = dirs.clone();
            let request = on_heap(|| references_across(remote, workspace_root, args, &dirs));
            return match reference_budget {
                Some(budget) => {
                    let sync_stage = crate::sync::types::SyncStageTracker::new();
                    let tracked = crate::sync::types::scope_sync_stage(
                        std::sync::Arc::clone(&sync_stage),
                        request,
                    );
                    match tokio::time::timeout_at(budget.deadline, tracked).await {
                        Ok(Ok(result)) => Ok(result),
                        Ok(Err(error)) if is_timeout_error(&error) => Ok(McpToolCallResult::error(
                            references_subrequest_timeout_message(budget, &error),
                        )),
                        Ok(Err(error)) => Err(error),
                        Err(_) => Ok(McpToolCallResult::error(references_busy_message(
                            budget,
                            sync_stage.get(),
                        ))),
                    }
                }
                None => request.await,
            };
        }
        let read_only = is_read_only_tool(tool_name, &args);
        let workspace_command = matches!(
            tool_name,
            "code_exec"
                | "code_check"
                | "code_lint"
                | "code_test"
                | "code_benchmarks"
                | "code_coverage"
                | "code_diagnose_failure"
        );
        // A budgeted reference call stops waiting for the checkout at its deadline (#1814); a
        // budgeted definition is bounded by `execute_tool_at`, which reads the queue stage.
        let queue_deadline = reference_budget.map(|budget| budget.deadline);
        let Some(_locks) = locks::acquire(
            workspace_root,
            tool_name,
            read_only,
            workspace_command,
            queue_deadline,
        )
        .await
        else {
            let budget = reference_budget.expect("only a deadline ends the wait");
            return Ok(McpToolCallResult::error(references_busy_message(
                budget,
                Some(crate::sync::types::QUEUED_FOR_WRITER),
            )));
        };
        // A pull names checkout-relative artifact paths that need not exist locally (#1145).
        if tool_name == "code_pull" {
            return on_heap(|| {
                dispatch_tool_with(&placement, remote, workspace_root, tool_name, args)
            })
            .await;
        }
        // Normalize path parameter across aliases: path, file_path, file, package, crate (#673, #900)
        let mut args = args;
        let initial_path = args
            .get("path")
            .or_else(|| args.get("file_path"))
            .or_else(|| args.get("file"))
            .or_else(|| args.get("package"))
            .or_else(|| args.get("crate"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        if let Some(ref p) = initial_path
            && let Some(obj) = args.as_object_mut()
            && !obj.contains_key("path")
        {
            obj.insert("path".into(), serde_json::Value::String(p.clone()));
        }

        // A path in a nested project of another language goes to a node that serves it (#125, #673).
        // Route before resolving symbols so cross-language symbol lookups hit the right language engine.
        let remote = crate::cluster::route_for_path(
            remote,
            workspace_root,
            routed_path(tool_name, initial_path.as_deref(), workspace_root),
        );
        let remote = match reference_budget {
            Some(budget) => match tokio::time::timeout_at(budget.deadline, remote).await {
                Ok(result) => result?,
                Err(_) => {
                    return Ok(McpToolCallResult::error(references_busy_message(
                        budget, None,
                    )));
                }
            },
            None => remote.await?,
        };

        let resolved = resolve_symbol_args(
            &placement,
            remote,
            workspace_root,
            tool_name,
            args,
            reference_budget,
        );
        let resolved = match resolved.await {
            // What the index did not have yet can be the very name.
            Err(error)
                if !is_timeout_error(&error) && !crate::session::is_connection_error(&error) =>
            {
                crate::session::retain_busy_indexing_notes(workspace_root);
                if !crate::session::has_indexing_notes(workspace_root) {
                    return Err(error);
                }
                let text = format!("{error:#}");
                return with_indexing_notes(Ok(McpToolCallResult::error(text)), workspace_root);
            }
            resolved => resolved?,
        };
        let args = match resolved {
            SymbolResolution::Dispatch(args, budget) => {
                reference_budget = budget.or(reference_budget);
                // The name resolved to a position. A server that does not report its indexing
                // may have answered an empty list on the way (the qualified name before the
                // bare one): that was about the lookup, not about this tool's answer (#1969).
                crate::session::retain_busy_indexing_notes(workspace_root);
                args
            }
            SymbolResolution::Respond(result) => return Ok(result),
        };
        // Resolved symbol positions obey the same contract, including a supplied selection end.
        validate_position_arguments(tool_name, &args)?;
        // A path in a nested project of another language goes to a node that serves it (#125).
        let final_path = args
            .get("path")
            .and_then(|value| value.as_str())
            .map(str::to_owned);
        let remote = crate::cluster::route_for_path(
            remote,
            workspace_root,
            routed_path(tool_name, final_path.as_deref(), workspace_root),
        );
        let remote = match reference_budget {
            Some(budget) => match tokio::time::timeout_at(budget.deadline, remote).await {
                Ok(result) => result?,
                Err(_) => {
                    return Ok(McpToolCallResult::error(references_busy_message(
                        budget, None,
                    )));
                }
            },
            None => remote.await?,
        };
        let dispatch =
            on_heap(|| dispatch_tool_with(&placement, remote, workspace_root, tool_name, args));
        let result = match reference_budget {
            Some(budget) => {
                let sync_stage = crate::sync::types::SyncStageTracker::new();
                let tracked = crate::sync::types::scope_sync_stage(
                    std::sync::Arc::clone(&sync_stage),
                    dispatch,
                );
                match tokio::time::timeout_at(budget.deadline, tracked).await {
                    Ok(Ok(result)) => Ok(result),
                    Ok(Err(error)) if is_timeout_error(&error) => Ok(McpToolCallResult::error(
                        references_subrequest_timeout_message(budget, &error),
                    )),
                    Ok(Err(error)) => Err(error),
                    Err(_) => Ok(McpToolCallResult::error(references_busy_message(
                        budget,
                        sync_stage.get(),
                    ))),
                }
            }
            None => dispatch.await,
        };
        with_indexing_notes(result, workspace_root)
    }))
}
