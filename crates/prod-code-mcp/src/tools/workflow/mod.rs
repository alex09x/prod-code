/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Bounded composition of investigation, guarded text edits and explicit verification.
mod changed_checks;
#[cfg(test)]
mod changed_checks_tests;
mod changes;
mod metadata;
#[cfg(test)]
mod metadata_tests;
#[cfg(test)]
mod mutation_api_tests;
#[cfg(test)]
mod mutation_plan_tests;
#[cfg(test)]
mod mutation_review_tests;
mod mutations;
mod operation_failure;
mod plan;
#[cfg(test)]
mod read_adapter_tests;
mod references;
#[cfg(test)]
mod review_regressions;
#[cfg(test)]
mod rollback_tests;
mod runner;
mod schema;
mod search;
mod short_form;
#[cfg(test)]
mod symbol_step_tests;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
mod verification;
#[cfg(test)]
mod verification_scope_tests;
#[cfg(test)]
mod verification_tests;

use super::{execute_tool_with, execution::resolve_workspace_root, symbols};
use crate::protocol::{McpContentItem, McpToolCallResult};
use anyhow::{Context, Result, bail};
use mutations::result_text;
use serde_json::{Value, json};
use std::{net::SocketAddr, path::Path};

pub(super) fn tool_schema() -> crate::protocol::McpTool {
    schema::tool()
}

/// [`execute_with`] over a store that remembers nothing, for the tests that run a workflow
/// directly.
#[cfg(test)]
pub(super) async fn execute(
    remote: SocketAddr,
    configured: &Path,
    args: Value,
) -> Result<McpToolCallResult> {
    execute_with(
        &crate::cluster::PlacementStore::default(),
        remote,
        configured,
        args,
    )
    .await
}

/// A call of the tool, with notes of its own. It goes to the heap here: whoever holds its future
/// by value has room for it in the frame that every other tool runs above.
pub(super) fn call(
    placement: crate::cluster::PlacementStore,
    remote: SocketAddr,
    configured: std::path::PathBuf,
    args: Value,
) -> futures_util::future::BoxFuture<'static, Result<McpToolCallResult>> {
    let call = async move { execute_with(&placement, remote, &configured, args).await };
    Box::pin(crate::session::with_own_notes(call))
}

pub(super) async fn execute_with(
    placement: &crate::cluster::PlacementStore,
    remote: SocketAddr,
    configured: &Path,
    mut args: Value,
) -> Result<McpToolCallResult> {
    // The detach window is the server's; the plan refuses fields it does not know.
    if let Some(object) = args.as_object_mut() {
        object.remove("detach_after_secs");
    }
    let plan = plan::Plan::parse(short_form::expand(args)?)?;
    let structured = plan.structured;
    let mut selection = json!({});
    if let Some(workspace) = &plan.workspace {
        selection["workspace"] = json!(workspace);
    }
    // Reuse the existing selector and confinement contract; the workflow has one root.
    let root = resolve_workspace_root(configured, "code_definition", &mut selection)?;
    verification::preflight(&plan, &root)?;
    let only_reads = plan.only_reads();
    let steps = Box::pin(runner::run(plan, |tool, args| {
        let root = root.clone();
        let placement = placement.clone();
        async move { invoke_with(&placement, remote, &root, &tool, args).await }
    }));
    let report = match only_reads {
        true => symbols::while_reading(steps).await,
        false => steps.await,
    };
    let mut result = McpToolCallResult::text(serde_json::to_string(&report)?);
    if structured {
        result.structured_content = Some(report);
    }
    Ok(result)
}

#[cfg(test)]
async fn invoke(remote: SocketAddr, root: &Path, tool: &str, args: Value) -> Result<Value> {
    invoke_with(
        &crate::cluster::PlacementStore::default(),
        remote,
        root,
        tool,
        args,
    )
    .await
}

async fn invoke_with(
    placement: &crate::cluster::PlacementStore,
    remote: SocketAddr,
    root: &Path,
    tool: &str,
    mut args: Value,
) -> Result<Value> {
    prepare_arguments(root, tool, &mut args)
        .map_err(|error| operation_failure::before(tool, error))?;
    invoke_prepared(placement, remote, root, tool, args).await
}

fn prepare_arguments(root: &Path, tool: &str, args: &mut Value) -> Result<()> {
    plan::validate_adapter_arguments(tool, args)?;
    let args_obj = args.as_object_mut().context("args must be an object")?;
    for key in super::execution::PATH_HINT_KEYS {
        if args_obj
            .get(*key)
            .is_some_and(|v| v.is_null() || v.as_str().is_some_and(|path| path.trim().is_empty()))
        {
            args_obj.remove(*key);
        }
    }
    if !args_obj.contains_key("path")
        && let Some(alias_path) = super::execution::PATH_HINT_KEYS
            .iter()
            .find_map(|key| args_obj.get(*key).and_then(Value::as_str))
            .map(str::to_owned)
    {
        args_obj.insert("path".into(), json!(alias_path));
    }
    let has_budget = args_obj.contains_key("budget_ms");
    // Always confine explicitly, including when the workflow selected its default root.
    args["workspace"] = json!(root);
    resolve_workspace_root(root, "code_definition", args)?;
    let args_obj = args.as_object_mut().context("args must be an object")?;
    args_obj.remove("workspace");
    // The default budget of a lookup is no argument of the workflow's own steps.
    if !has_budget && !tool.starts_with("code_") {
        args_obj.remove("budget_ms");
    }
    Ok(())
}

async fn invoke_prepared(
    placement: &crate::cluster::PlacementStore,
    remote: SocketAddr,
    root: &Path,
    tool: &str,
    args: Value,
) -> Result<Value> {
    // The other tools put the notes under their answers themselves.
    let has_notes = matches!(tool, "resolve" | "symbols" | "grep" | "read");
    if has_notes {
        let _ = crate::session::take_indexing_notes(root);
    }
    let _read_guard = if matches!(tool, "resolve" | "symbols" | "grep") {
        Some(
            super::execution::workspace_mutation_lock(root)
                .read_owned()
                .await,
        )
    } else {
        None
    };
    let remote = if matches!(tool, "resolve" | "symbols") {
        crate::cluster::route_for_path(remote, root, args.get("path").and_then(Value::as_str))
            .await?
    } else {
        remote
    };
    // Boxed, because the futures of these steps are nested deeper than rustc computes a layout.
    let mut outcome = match tool {
        "preview" | "apply" | "rollback" | "verify" => {
            Box::pin(mutations::invoke(placement, remote, root, tool, args)).await
        }
        "plan_checks" => Box::pin(changed_checks::plan(placement, remote, root, args)).await,
        "verify_changed" => Box::pin(changed_checks::verify(placement, remote, root, args)).await,
        "read" => {
            let servers = changes::Servers { placement, remote };
            Box::pin(changes::read(&servers, root, args)).await
        }
        "checkpoints" => {
            let limit = plan::limit(&args, 8)?;
            Ok(changes::Checkpoints::of(placement, root)?.list(limit))
        }
        "grep" => search::grep(remote, root, args).await,
        "resolve" => {
            let symbol = args
                .get("symbol")
                .and_then(Value::as_str)
                .context("resolve requires symbol")?;
            let hint = args
                .get("path")
                .and_then(Value::as_str)
                .map(|path| super::resolve_file_path(root, path));
            let hit = symbols::resolve_symbol(remote, root, symbol, hint.as_deref()).await?;
            hit_value(root, hit)
        }
        "symbols" => {
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .context("symbols requires query")?;
            let limit = plan::limit(&args, 8)?;
            let ranked = super::symbol_handlers::search_ranked_symbols(
                remote,
                root,
                query,
                args.get("path").and_then(Value::as_str),
                limit,
            )
            .await?;
            let truncated = ranked.hits.len() > limit || ranked.raw_capped;
            let items = ranked
                .hits
                .into_iter()
                .take(limit)
                .map(|hit| hit_value(root, hit))
                .collect::<Result<Vec<_>>>()?;
            Ok(json!({"items":items,"truncated":truncated,"exhaustive":false}))
        }
        _ => {
            let result = run_tool(placement, remote, root, tool, args).await?;
            let mut data = result
                .structured_content
                .as_ref()
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let text = result
                .content
                .into_iter()
                .map(|content| match content {
                    McpContentItem::Text { text } => text,
                })
                .collect::<Vec<_>>()
                .join("\n");
            if result.is_error {
                bail!("{text}");
            }
            data.insert("text".into(), json!(text));
            Ok(Value::Object(data))
        }
    };
    if has_notes {
        let notes = crate::session::take_indexing_notes(root);
        if !notes.is_empty()
            && let Ok(value) = &mut outcome
            && let Some(object) = value.as_object_mut()
        {
            object.extend(super::inspection_handlers::indexing_structured(&notes));
        }
    }
    outcome
}

/// Runs another tool the way the server runs a call of its own: as a task with a stack to itself.
/// Polled below a workflow instead, the two together overflowed a worker thread's stack in a debug
/// build. Dropping the returned future ends the call.
async fn run_tool(
    placement: &crate::cluster::PlacementStore,
    remote: SocketAddr,
    root: &Path,
    tool: &str,
    args: Value,
) -> Result<McpToolCallResult> {
    on_own_stack(tool_call(placement, remote, root, tool, args)).await?
}

/// The call of another tool, with its type erased: the dispatch of every tool holds the workflow,
/// and one future type that holds itself is more than the compiler looks through.
fn tool_call(
    placement: &crate::cluster::PlacementStore,
    remote: SocketAddr,
    root: &Path,
    tool: &str,
    args: Value,
) -> futures_util::future::BoxFuture<'static, Result<McpToolCallResult>> {
    let (placement, root, tool) = (placement.clone(), root.to_path_buf(), tool.to_owned());
    Box::pin(async move { execute_tool_with(placement, remote, &root, &tool, args).await })
}

async fn on_own_stack<F>(work: F) -> Result<F::Output>
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    let mut task = tokio::task::JoinSet::new();
    task.spawn(work);
    task.join_next()
        .await
        .context("the tool call ended without an answer")?
        .context("the tool call did not finish")
}

fn hit_value(root: &Path, hit: symbols::SymbolHit) -> Result<Value> {
    let normalized = std::fs::canonicalize(&hit.path).unwrap_or_else(|_| hit.path.clone());
    let path = normalized
        .strip_prefix(root)
        .context("symbol candidate is outside the workflow workspace")?;
    let path = path.to_str().context("symbol path is not valid UTF-8")?;
    Ok(
        json!({"path":path,"line":hit.line,"character":hit.col,"name":hit.name,"kind":hit.kind,"container":hit.container}),
    )
}
