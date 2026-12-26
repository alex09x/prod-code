/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `plan_checks` and `verify_changed`: the checks of a set of changed files. The caller names
//! files and kinds of checks; every command is chosen by prod-code.

use super::{changes, operation_failure};
use crate::exec::TimeLimits;
use crate::verify::VerifyKind;
use crate::verify::changed::{ChangedFile, Limits, Outcome, Plan, Request, Scope, Status};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Component, Path};

const MAX_FILES: usize = 200;
const DEFAULT_TIMEOUT_SECS: u64 = 100;
const FIELDS: [&str; 7] = [
    "files",
    "checks",
    "scope",
    "dependents",
    "filter",
    "timeout_secs",
    "idle_timeout_secs",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    files: Vec<File>,
    #[serde(default = "every_check")]
    checks: Vec<String>,
    #[serde(default)]
    scope: ScopeArg,
    #[serde(default)]
    dependents: bool,
    filter: Option<String>,
    timeout_secs: Option<u64>,
    idle_timeout_secs: Option<u64>,
}

/// A path, or an item of `changes` as a preview or an apply lists them.
#[derive(Deserialize)]
#[serde(untagged)]
enum File {
    Path(String),
    Change {
        path: String,
        effect: changes::Effect,
        to: Option<String>,
    },
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ScopeArg {
    #[default]
    Affected,
    Project,
}

fn every_check() -> Vec<String> {
    ["format", "check", "lint", "test"]
        .map(String::from)
        .to_vec()
}

fn kind(name: &str) -> Result<VerifyKind> {
    Ok(match name {
        "format" => VerifyKind::Format,
        "check" => VerifyKind::Check,
        "lint" => VerifyKind::Lint,
        "test" => VerifyKind::Test,
        _ => bail!("unknown check {name}; choose format, check, lint or test"),
    })
}

/// Refuses what cannot be right before any step of the plan runs. References are checked again
/// once they have values.
pub(super) fn validate(tool: &str, args: &Value) -> Result<()> {
    let object = args.as_object().context("args must be an object")?;
    if let Some(key) = object.keys().find(|key| !FIELDS.contains(&key.as_str())) {
        bail!(
            "unsupported {tool} argument {key}; it takes {}",
            FIELDS.join(", ")
        );
    }
    ensure!(object.contains_key("files"), "{tool} requires files");
    ensure!(
        tool != "verify_changed" || object.contains_key("checks"),
        "verify_changed requires checks, a list of format, check, lint and test"
    );
    let has_reference = object.values().any(contains_reference);
    if !has_reference {
        parse(args)?;
    }
    Ok(())
}

fn contains_reference(value: &Value) -> bool {
    super::references::is_reference(value)
        || value
            .as_array()
            .is_some_and(|items| items.iter().any(contains_reference))
}

fn parse(args: &Value) -> Result<(Request, TimeLimits)> {
    let args: Args = serde_json::from_value(args.clone())
        .context("files is a list of paths, or of the changes a preview or an apply returned")?;
    ensure!(
        !args.files.is_empty() && args.files.len() <= MAX_FILES,
        "files takes 1 to {MAX_FILES} paths"
    );
    let timeout = args.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS);
    ensure!(
        (1..=600).contains(&timeout),
        "timeout_secs, the limit of each command, must be 1..=600"
    );
    let idle = args.idle_timeout_secs;
    ensure!(
        idle.is_none_or(|idle| (1..=600).contains(&idle)),
        "idle_timeout_secs, how long a command may show no progress, must be 1..=600"
    );
    let limits = TimeLimits {
        total_secs: timeout,
        idle_secs: idle.unwrap_or(0),
    };
    let mut checks = Vec::new();
    for name in &args.checks {
        let kind = kind(name)?;
        if !checks.contains(&kind) {
            checks.push(kind);
        }
    }
    ensure!(!checks.is_empty(), "checks names nothing to run");
    // The cheap ones first, and a test only of what compiles.
    checks.sort_by_key(|kind| match kind {
        VerifyKind::Format => 0,
        VerifyKind::Check => 1,
        VerifyKind::Lint => 2,
        _ => 3,
    });
    let filter = args.filter.filter(|filter| !filter.trim().is_empty());
    ensure!(
        filter.is_none() || checks.contains(&VerifyKind::Test),
        "filter is for tests, and checks names no test"
    );
    if let Some(filter) = &filter {
        super::verification::is_name(filter)?;
    }
    let mut files = Vec::new();
    for file in args.files {
        match file {
            File::Path(path) => files.push((path, None)),
            File::Change { path, effect, to } => {
                let gone = matches!(effect, changes::Effect::Delete | changes::Effect::Move);
                files.push((path, Some(gone)));
                files.extend(to.map(|to| (to, Some(false))));
            }
        }
    }
    let files = files
        .into_iter()
        .map(|(path, gone)| {
            Ok(ChangedFile {
                path: relative(&path)?,
                // Settled against the disk once the checkout is known.
                gone: gone.unwrap_or(false),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let request = Request {
        files,
        checks,
        scope: match args.scope {
            ScopeArg::Affected => Scope::Affected,
            ScopeArg::Project => Scope::Project,
        },
        dependents: args.dependents,
        filter,
        edited: BTreeSet::new(),
    };
    Ok((request, limits))
}

fn relative(raw: &str) -> Result<String> {
    let mut parts = Vec::new();
    for part in Path::new(raw).components() {
        match part {
            Component::Normal(name) => parts.push(name.to_str().context("paths must be UTF-8")?),
            Component::CurDir => {}
            _ => bail!("{raw}: files are named relative to the workspace, without parent segments"),
        }
    }
    ensure!(!parts.is_empty(), "files names the workspace root");
    Ok(parts.join("/"))
}

/// The request about the checkout at `root`, with what is known of earlier edits.
fn request(
    placement: &crate::cluster::PlacementStore,
    root: &Path,
    args: &Value,
) -> Result<(Request, TimeLimits)> {
    let (mut request, limits) = parse(args)?;
    let given = args["files"].as_array().into_iter().flatten();
    let only_paths: BTreeSet<String> = given
        .filter_map(Value::as_str)
        .filter_map(|path| relative(path).ok())
        .collect();
    for file in &mut request.files {
        let path = root.join(&file.path);
        if only_paths.contains(&file.path) {
            file.gone = std::fs::symlink_metadata(&path).is_err();
        }
        ensure!(!path.is_dir(), "{} is a directory; name files", file.path);
        ensure!(
            crate::sync::engine::workspace::missing_path_is_confined_to(root, &path)
                || std::fs::canonicalize(&path).is_ok_and(|path| path.starts_with(root)),
            "{} leads outside the workspace",
            file.path
        );
    }
    request.edited = changes::Checkpoints::of(placement, root)?.edited_paths();
    request
        .edited
        .extend(request.files.iter().map(|file| file.path.clone()));
    Ok((request, limits))
}

/// What would run, with nothing run but the question whether the node has the tools.
pub(super) async fn plan(
    placement: &crate::cluster::PlacementStore,
    remote: SocketAddr,
    root: &Path,
    args: Value,
) -> Result<Value> {
    let root = std::fs::canonicalize(root)?;
    let (request, _) = request(placement, &root, &args)?;
    let plan = planned(placement, remote, &root, request).await?.1;
    Ok(serde_json::to_value(&plan)?)
}

async fn planned(
    placement: &crate::cluster::PlacementStore,
    remote: SocketAddr,
    root: &Path,
    request: Request,
) -> Result<(Request, Plan)> {
    let (request, mut plan) = {
        let root = root.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let plan = crate::verify::changed::plan(&root, &request);
            (request, plan)
        })
        .await?
    };
    let asked = crate::verify::changed::probe(placement.directory(), remote, root, &mut plan);
    // A node that does not say leaves the plan as it is.
    let _ = tokio::time::timeout_at(super::runner::answer_by(), asked).await;
    Ok((request, plan))
}

pub(super) async fn verify(
    placement: &crate::cluster::PlacementStore,
    remote: SocketAddr,
    root: &Path,
    args: Value,
) -> Result<Value> {
    let refused = |error| operation_failure::before("verify_changed", error);
    let root = std::fs::canonicalize(root).map_err(|error| refused(error.into()))?;
    let (request, command) = request(placement, &root, &args).map_err(refused)?;
    let (policy, remote) = crate::cluster::place_call(&root, remote).map_err(refused)?;
    let work = async {
        let _exec = super::super::workspace_exec_lock(&root).lock_owned().await;
        let _read = super::super::execution::workspace_mutation_lock(&root)
            .read_owned()
            .await;
        let planned = planned(placement, remote, &root, request).await;
        let (request, plan) = planned.map_err(refused)?;
        let limits = Limits {
            filter: request.filter.as_deref(),
            command,
            deadline: super::runner::answer_by(),
        };
        let outcomes = crate::verify::changed::run(remote, &root, &plan, &limits).await;
        report(&plan, &outcomes)
    };
    crate::cluster::with_root_policy(&root, policy, Box::pin(work)).await
}

/// Every result, whatever the others were. The step fails unless all that ran passed.
fn report(plan: &Plan, outcomes: &[Outcome]) -> Result<Value> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for outcome in outcomes {
        *counts.entry(outcome.status.label()).or_default() += 1;
    }
    for skipped in &plan.skipped {
        *counts.entry(skipped.status).or_default() += 1;
    }
    let has = |status: Status| outcomes.iter().any(|outcome| outcome.status == status);
    let good = |outcome: &Outcome| matches!(outcome.status, Status::Passed | Status::NoTests);
    // Nobody has checked what a refused command would have.
    let refused = || {
        plan.skipped
            .iter()
            .filter(|check| check.status == "refused")
    };
    let status = if has(Status::Failed) {
        "failed"
    } else if !outcomes.iter().all(good) || refused().next().is_some() {
        "incomplete"
    } else if has(Status::Passed) {
        "passed"
    } else {
        "nothing_checked"
    };
    let results: Vec<_> = outcomes.iter().map(|outcome| &outcome.value).collect();
    let effects = json!({"operation":"verify_changed","status":status,"counts":counts});
    let value = json!({
        "status":status,"results":results,"paths":plan.paths,"skipped":plan.skipped,
        "uncertain":plan.uncertain,"effects":effects
    });
    if matches!(status, "passed" | "nothing_checked") {
        return Ok(value);
    }
    let mut bad: Vec<_> = outcomes
        .iter()
        .filter(|outcome| !good(outcome))
        .map(|outcome| {
            let value = &outcome.value;
            let text = |key: &str| value[key].as_str().unwrap_or_default().to_string();
            format!(
                "{} {} in {}: {}",
                text("language"),
                text("check"),
                text("project"),
                text("status")
            )
        })
        .collect();
    bad.extend(refused().map(|check| {
        let (language, kind) = (check.language, check.check.label());
        format!("{language} {kind} in {}: refused", check.project)
    }));
    Err(operation_failure::ChecksFailed {
        message: bad.join("; "),
        effects,
        value,
    }
    .into())
}
