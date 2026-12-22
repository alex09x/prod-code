/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::{changes, operation_failure::OperationFailure};
use crate::protocol::McpContentItem;
use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{net::SocketAddr, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyArgs {
    files: Vec<changes::PreparedFile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RollbackArgs {
    checkpoint: String,
    #[serde(default)]
    files: Vec<String>,
}

pub(super) async fn invoke(
    placement: &crate::cluster::PlacementStore,
    remote: SocketAddr,
    root: &Path,
    tool: &str,
    args: Value,
) -> Result<Value> {
    match tool {
        "preview" => preview(placement, remote, root, args).await,
        "apply" => apply(placement, root, args).await,
        "rollback" => rollback(placement, root, args).await,
        "verify" => verify(placement, remote, root, args).await,
        _ => bail!("unsupported mutation operation"),
    }
}

async fn preview(
    placement: &crate::cluster::PlacementStore,
    remote: SocketAddr,
    root: &Path,
    args: Value,
) -> Result<Value> {
    let request: changes::Request = serde_json::from_value(args)?;
    let servers = changes::Servers { placement, remote };
    let (placed, warnings) = changes::place(&servers, root, &request).await?;
    let preview = {
        let _read = super::super::execution::workspace_mutation_lock(root)
            .read_owned()
            .await;
        changes::prepare(root, &placed, request.patch.as_deref())?
    };
    let mut value = serde_json::to_value(&preview)?;
    if !warnings.is_empty() {
        value["refactoring_warnings"] = json!(warnings);
    }
    if request.validate {
        value["validation"] =
            validate(placement, remote, root, &preview, &request.also_check).await;
    }
    Ok(value)
}

/// What the analyzers say about every file of the proposal together, in memory. A proposal they
/// reject is still a preview, with `accepted: false`; one they could not check, for lack of time
/// or for another reason, has `accepted: null` and the `error`.
async fn validate(
    placement: &crate::cluster::PlacementStore,
    remote: SocketAddr,
    root: &Path,
    preview: &changes::Preview,
    also_check: &[String],
) -> Value {
    let removed: Vec<_> = preview
        .changes
        .iter()
        .filter(|change| {
            matches!(
                change.effect,
                changes::Effect::Delete | changes::Effect::Move
            )
        })
        .map(|change| change.path.as_str())
        .collect();
    let mut report = if preview.texts.is_empty() {
        json!({"accepted":null,"files":0})
    } else {
        let edits: Vec<_> = preview
            .texts
            .iter()
            .map(|(path, text)| json!({"path":path,"new_text":text}))
            .collect();
        let check = super::run_tool(
            placement,
            remote,
            root,
            "code_validate_edits",
            json!({"edits":edits,"also_check":also_check,"json":true}),
        );
        let not_checked = |error: String| json!({"accepted":null,"error":error});
        match tokio::time::timeout_at(super::runner::answer_by(), check).await {
            Ok(Ok(result)) => {
                let text = result_text(result.content);
                serde_json::from_str(&text).map_or_else(|_| not_checked(text), without_a_verdict)
            }
            Ok(Err(error)) => not_checked(format!("{error:#}")),
            Err(_) => not_checked(
                "the analyzers did not answer within the workflow's timeout_ms; the preview itself is complete".into(),
            ),
        }
    };
    if !removed.is_empty() {
        report["still_visible"] = json!(removed);
        report["note"] = json!(
            "the analyzers still see the deleted and moved files at their old paths, so what their removal breaks is not reported"
        );
    }
    report
}

/// `report`, with `accepted: null` when its only errors say that a file was not checked: that is
/// no verdict about the proposal.
fn without_a_verdict(mut report: Value) -> Value {
    let errors: Vec<_> = report["reports"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|file| file["items"].as_array().into_iter().flatten())
        .filter(|item| item["severity"] == "error")
        .collect();
    let unchecked = !errors.is_empty()
        && errors
            .iter()
            .all(|item| item["code"] == "prod-code-validation-incomplete");
    if unchecked && report["compiler"].is_null() {
        report["accepted"] = Value::Null;
    }
    report
}

pub(super) fn result_text(content: Vec<McpContentItem>) -> String {
    content
        .into_iter()
        .map(|item| match item {
            McpContentItem::Text { text } => text,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn refused(error: anyhow::Error) -> anyhow::Error {
    OperationFailure {
        error,
        effects: json!({"operation":"apply","status":"refused","writes":0}),
    }
    .into()
}

/// The gates of every cooperating writer of the checkout, held while they are alive.
async fn writer_gates(root: &Path) -> impl Sized {
    (
        super::super::workspace_exec_lock(root).lock_owned().await,
        super::super::workspace_writer::workspace_writer_gate(root)
            .lock_owned()
            .await,
        super::super::execution::workspace_mutation_lock(root)
            .write_owned()
            .await,
    )
}

struct Written {
    touched: Vec<String>,
    checkpoint: Option<String>,
}

/// Saves a checkpoint, then writes. A failed write says how it left every file; its checkpoint
/// stays unless everything is as it was.
fn write(
    placement: &crate::cluster::PlacementStore,
    root: &Path,
    operation: &str,
    changes: &[changes::Change],
) -> Result<Written> {
    let checkpoints = changes::Checkpoints::of(placement, root)?;
    let checkpoint = checkpoints.save(root, changes).map_err(|error| {
        let error = error.context("nothing was written");
        OperationFailure {
            error,
            effects: json!({"operation":operation,"status":"refused","writes":0}),
        }
    })?;
    match changes::write(root, changes) {
        Ok(touched) => Ok(Written {
            touched,
            checkpoint,
        }),
        Err(error) => {
            let (status, files) = changes::state_after_failure(root, changes);
            let undone = status == "rolled_back";
            if let Some(id) = checkpoint.as_deref().filter(|_| undone) {
                checkpoints.forget(id);
            }
            Err(OperationFailure {
                error,
                effects: json!({
                    "operation":operation,"status":status,"writes_possible":!undone,"files":files,
                    "checkpoint":checkpoint.filter(|_| !undone)
                }),
            }
            .into())
        }
    }
}

async fn apply(
    placement: &crate::cluster::PlacementStore,
    root: &Path,
    args: Value,
) -> Result<Value> {
    let request: ApplyArgs = serde_json::from_value(args).map_err(|error| refused(error.into()))?;
    let _gates = writer_gates(root).await;
    // Everything is checked before the first write. No check here stops another program from
    // writing in between.
    let changes = changes::recheck(root, &request.files).map_err(refused)?;
    let summaries: Vec<_> = changes.iter().map(changes::Change::summary).collect();
    let Written {
        touched,
        checkpoint,
    } = write(placement, root, "apply", &changes)?;
    Ok(json!({
        "touched":touched,
        "changes":summaries,
        "checkpoint":checkpoint,
        "effects":{
            "operation":"apply","status":"applied","affected_files":touched.len(),"files":summaries,
            "checkpoint":checkpoint
        }
    }))
}

/// Takes an applied change set back. Any conflict refuses all of it, so that `files` can leave
/// the file out deliberately.
async fn rollback(
    placement: &crate::cluster::PlacementStore,
    root: &Path,
    args: Value,
) -> Result<Value> {
    let refused = |error: anyhow::Error, files: Value| OperationFailure {
        error,
        effects: json!({"operation":"rollback","status":"refused","writes":0,"files":files}),
    };
    let request: RollbackArgs =
        serde_json::from_value(args).map_err(|error| refused(error.into(), json!([])))?;
    let _gates = writer_gates(root).await;
    let plan = changes::Checkpoints::of(placement, root)
        .and_then(|checkpoints| {
            changes::rollback(root, &checkpoints, &request.checkpoint, &request.files)
        })
        .map_err(|error| refused(error, json!([])))?;
    if plan.conflicts > 0 {
        return Err(refused(
            anyhow!(
                "{} of {} file(s) changed since in a way that would be lost; nothing was written. Name the others in `files` to take only those back",
                plan.conflicts,
                plan.files.len()
            ),
            json!(plan.files),
        )
        .into());
    }
    if plan.changes.is_empty() {
        return Ok(json!({
            "touched":[],"files":plan.files,
            "effects":{"operation":"rollback","status":"nothing_to_do","writes":0,"files":plan.files}
        }));
    }
    let Written {
        touched,
        checkpoint,
    } = write(placement, root, "rollback", &plan.changes)?;
    plan.finish(root);
    Ok(json!({
        "touched":touched,
        "files":plan.files,
        "checkpoint":checkpoint,
        "effects":{
            "operation":"rollback","status":"applied","affected_files":touched.len(),
            "files":plan.files,"checkpoint":checkpoint
        }
    }))
}

async fn verify(
    placement: &crate::cluster::PlacementStore,
    remote: SocketAddr,
    root: &Path,
    args: Value,
) -> Result<Value> {
    let (tool, args) = super::verification::request(root, args)
        .map_err(|error| super::operation_failure::before("verify", error))?;
    let result = crate::verify::plan::scoped::with_narrow_scope(super::super::execute_tool_with(
        placement.clone(),
        remote,
        root,
        tool,
        args,
    ))
    .await
    .context("verification request failed")
    .map_err(|error| {
        if error.is::<crate::verify::plan::scoped::WorkflowPlanRefusal>() {
            return super::operation_failure::before("verify", error);
        }
        OperationFailure {
            error,
            effects: json!({"operation":"verify","status":"not_confirmed","may_be_running":true}),
        }
        .into()
    })?;
    let mut data = result
        .structured_content
        .as_ref()
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let text = result_text(result.content);
    if result.is_error {
        return Err(OperationFailure {
            error: anyhow!(text),
            effects: json!({"operation":"verify","status":"failed"}),
        }
        .into());
    }
    data.insert("text".into(), json!(text));
    data.insert(
        "effects".into(),
        json!({"operation":"verify","status":"passed"}),
    );
    Ok(Value::Object(data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_nobody_checked_is_no_verdict() {
        let report = |codes: &[&str]| {
            let items: Vec<_> = codes
                .iter()
                .map(|code| json!({"severity":"error","code":code}))
                .collect();
            without_a_verdict(json!({"accepted":false,"compiler":null,"reports":[{"items":items}]}))
        };
        let unchecked = "prod-code-validation-incomplete";
        assert_eq!(report(&[unchecked])["accepted"], Value::Null);
        assert_eq!(report(&[unchecked, "E0308"])["accepted"], false);
        assert_eq!(report(&["E0308"])["accepted"], false);
        // The compiler's own refusal stands.
        let refused = json!({"accepted":false,"compiler":{"ok":false},"reports":[
            {"items":[{"severity":"error","code":unchecked}]}
        ]});
        assert_eq!(without_a_verdict(refused)["accepted"], false);
    }
}
