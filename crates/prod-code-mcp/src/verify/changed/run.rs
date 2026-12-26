/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Runs a plan. Projects run beside each other, a few at a time; the checks of one project run
//! one after another, because they share its build directory. What one project comes to never
//! stops another.

use super::outcome::{Outcome, Status};
use super::{Check, Plan};
use crate::exec::{Destination, TimeLimits};
use crate::verify::plan::scoped::ScopedVerification;
use crate::verify::types::VerifyKind;
use anyhow::Result;
use futures_util::{StreamExt, stream};
use std::net::SocketAddr;
use std::path::Path;
use tokio::time::Instant;

const PROJECTS_AT_ONCE: usize = 3;

pub(crate) struct Limits<'a> {
    pub filter: Option<&'a str>,
    /// For each command, on the node.
    pub command: TimeLimits,
    /// When the whole answer has to be ready.
    pub deadline: Instant,
}

/// The node that runs `check`: the one that serves the language of its project, or another one
/// that was found to have its tool.
pub(super) async fn node_for(
    remote: SocketAddr,
    root: &Path,
    check: &Check,
) -> Result<Destination> {
    if let Some(node) = check.node {
        return Ok(Destination::visit(node));
    }
    if check.project == "." {
        return Ok(remote.into());
    }
    let node = crate::cluster::route_for_path(remote, root, Some(&check.project)).await?;
    Ok(node.into())
}

/// The outcome of every check of `plan`, in its order.
pub(crate) async fn run(
    remote: SocketAddr,
    root: &Path,
    plan: &Plan,
    limits: &Limits<'_>,
) -> Vec<Outcome> {
    let mut projects: Vec<Vec<usize>> = Vec::new();
    for (index, check) in plan.checks.iter().enumerate() {
        let same = |other: &Vec<usize>| {
            let other = &plan.checks[other[0]];
            (other.language, &other.project) == (check.language, &check.project)
        };
        match projects.iter_mut().find(|project| same(project)) {
            Some(project) => project.push(index),
            None => projects.push(vec![index]),
        }
    }
    let mut outcomes: Vec<(usize, Outcome)> = stream::iter(projects)
        .map(|project| async move {
            let mut done = Vec::new();
            // A test of a project that does not compile only says so again.
            let mut broken: Option<&str> = None;
            for index in project {
                let check = &plan.checks[index];
                let outcome = match broken {
                    Some(id) if check.check != VerifyKind::Format => Outcome::without_run(
                        check,
                        Status::NotStarted,
                        format!("{id} failed, and this needs the project to compile"),
                    ),
                    _ => run_one(remote, root, check, limits).await,
                };
                let compiles = matches!(check.language, "rust" | "go" | "cpp" | "swift");
                if compiles && check.check == VerifyKind::Check && outcome.status == Status::Failed
                {
                    broken = Some(&check.id);
                }
                done.push((index, outcome));
            }
            done
        })
        .buffer_unordered(PROJECTS_AT_ONCE)
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .flatten()
        .collect();
    outcomes.sort_by_key(|(index, _)| *index);
    outcomes.into_iter().map(|(_, outcome)| outcome).collect()
}

async fn run_one(remote: SocketAddr, root: &Path, check: &Check, limits: &Limits<'_>) -> Outcome {
    if let Some(available) = check.available.as_ref().filter(|found| !found.ok) {
        return Outcome::without_run(check, Status::ToolUnavailable, available.lack());
    }
    if Instant::now() >= limits.deadline {
        let reason = "the workflow's timeout_ms ended before its turn".to_string();
        return Outcome::without_run(check, Status::NotStarted, reason);
    }
    let planned = ScopedVerification {
        subdir: (check.project != ".").then(|| check.project.clone()),
        language: check.language,
        tools: check.tools.clone(),
        command: check.command.clone(),
    };
    let work = async {
        let node = node_for(remote, root, check).await?;
        crate::verify::execute::run_planned(
            node,
            root,
            planned,
            check.check,
            limits.filter,
            limits.command,
            &[],
            |_| {},
        )
        .await
    };
    match tokio::time::timeout_at(limits.deadline, work).await {
        Ok(Ok(report)) => Outcome::of(check, &report),
        Ok(Err(error)) => {
            let text = format!("{error:#}");
            Outcome::without_run(check, status_of_error(&text), text)
        }
        Err(_) => Outcome::without_run(
            check,
            Status::NotConfirmed,
            "the workflow's timeout_ms ended first; the command may still be running".to_string(),
        ),
    }
}

/// What an answer without a result means.
fn status_of_error(text: &str) -> Status {
    if text.contains("The command did not start") {
        // The node refused it, for example because its disk is nearly full.
        Status::NotStarted
    } else if text.contains("failed to start") {
        Status::ToolUnavailable
    } else {
        Status::NotConfirmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusing_node_is_no_missing_tool() {
        let refused = "remote test failed to start: refused: node mac has only 4% free on /w. The command did not start. No other eligible node was available.: command: swift test";
        assert_eq!(status_of_error(refused), Status::NotStarted);
        let missing =
            "remote test failed to start: failed to start swift: No such file or directory";
        assert_eq!(status_of_error(missing), Status::ToolUnavailable);
        let lost =
            "lost the connection to the gateway during exec; the command's result is unknown";
        assert_eq!(status_of_error(lost), Status::NotConfirmed);
    }
}
