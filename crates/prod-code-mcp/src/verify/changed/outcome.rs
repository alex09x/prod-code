/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What came of a check, in few words: a missing tool, a filter without a match and a failing
//! test are different answers.

use super::Check;
use crate::verify::types::{VerifyKind, VerifyReport, format_failure_output};
use serde_json::{Value, json};

const MAX_DIAGNOSTICS: usize = 10;
const MAX_FAILURES: usize = 5;
const MAX_OUTPUT_BYTES: usize = 800;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Status {
    Passed,
    Failed,
    /// The filter, or the choice of test files, selected nothing.
    NoTestsMatched,
    /// It succeeded, and there was no test to run.
    NoTests,
    ToolUnavailable,
    TimedOut,
    /// No answer came: the command may still be running.
    NotConfirmed,
    /// It was not started.
    NotStarted,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::NoTestsMatched => "no_tests_matched",
            Self::NoTests => "no_tests",
            Self::ToolUnavailable => "tool_unavailable",
            Self::TimedOut => "timed_out",
            Self::NotConfirmed => "not_confirmed",
            Self::NotStarted => "not_started",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Outcome {
    pub status: Status,
    pub value: Value,
}

impl Outcome {
    pub fn without_run(check: &Check, status: Status, reason: String) -> Self {
        let mut value = head(check, status);
        value["reason"] = json!(reason);
        Self { status, value }
    }

    pub fn of(check: &Check, report: &VerifyReport) -> Self {
        let missing = missing_tool(report);
        let status = if missing.is_some() {
            Status::ToolUnavailable
        } else {
            status_of(check, report)
        };
        let mut value = head(check, status);
        value["duration_ms"] = json!(report.duration_ms);
        value["exit_code"] = json!(report.exit_code);
        if let Some(missing) = missing {
            value["reason"] = json!(missing);
        }
        // On the node of the checkout it is no news.
        if let Some(executor) = report.executor.as_ref().filter(|_| check.node.is_some()) {
            value["node"] = json!(executor.node);
        }
        if let Some(limit) = report.stopped_by() {
            value["stopped_by"] = json!(limit);
        }
        if check.check == VerifyKind::Test {
            value["tests"] = json!({"passed":report.tests_passed,"failed":report.tests_failed});
        }
        if !report.diagnostics.is_empty() {
            let mut worst: Vec<_> = report.diagnostics.iter().collect();
            worst.sort_by_key(|diagnostic| diagnostic.level != "error");
            let shown: Vec<_> = worst
                .iter()
                .take(MAX_DIAGNOSTICS)
                .map(|diagnostic| diagnostic.render())
                .collect();
            value["diagnostics"] = json!(shown);
            let more = worst.len().saturating_sub(MAX_DIAGNOSTICS);
            if more > 0 {
                value["more_diagnostics"] = json!(more);
            }
        }
        if !report.failures.is_empty() {
            let shown: Vec<_> = report
                .failures
                .iter()
                .take(MAX_FAILURES)
                .map(|failure| {
                    let output = format_failure_output(&failure.output, MAX_OUTPUT_BYTES);
                    json!({"test":failure.name,"output":output})
                })
                .collect();
            value["failures"] = json!(shown);
            let more = report.failures.len().saturating_sub(MAX_FAILURES);
            if more > 0 {
                value["more_failures"] = json!(more);
            }
        }
        let explained = !report.failures.is_empty() || report.errors() > 0;
        if !matches!(status, Status::Passed | Status::NoTests) && !explained {
            value["output"] = json!(format_failure_output(&report.tail, MAX_OUTPUT_BYTES));
        }
        if let Some(platform) = &report.platform {
            value["platform"] = json!(platform);
        }
        Self { status, value }
    }
}

fn head(check: &Check, status: Status) -> Value {
    json!({
        "id":check.id,"check":check.check.label(),"language":check.language,
        "project":check.project,"status":status.label(),"extent":check.extent,
        "command":check.shown
    })
}

fn status_of(check: &Check, report: &VerifyReport) -> Status {
    let none_ran =
        report.kind == VerifyKind::Test && report.tests_passed + report.tests_failed == 0;
    let says_so = ["No tests found", "No test files found", "no tests ran"]
        .iter()
        .any(|said| report.tail.contains(said));
    if report.timed_out {
        Status::TimedOut
    } else if report.matched_no_tests() || none_ran && says_so {
        Status::NoTestsMatched
    } else if report.ok() && none_ran && counts_tests(check) {
        Status::NoTests
    } else if report.ok() {
        Status::Passed
    } else {
        Status::Failed
    }
}

/// Whether the runner's output is one whose tests are counted. A command the project wrote, a
/// package script and `make test` print what they like.
fn counts_tests(check: &Check) -> bool {
    check.extent != "configured"
        && match check.language {
            "typescript" => matches!(check.tool.as_str(), "vitest" | "jest" | "bun"),
            "cpp" => check.tool != "make",
            "swift" => check.tool == "swift",
            _ => true,
        }
}

/// What the node lacks, when that is why the command failed.
fn missing_tool(report: &VerifyReport) -> Option<String> {
    if report.ok() || report.tests_passed + report.tests_failed > 0 {
        return None;
    }
    let program = report.command.first().map_or("", String::as_str);
    let line = report.tail.lines().find(|line| {
        ["pytest", "unittest", "ruff", "black"]
            .iter()
            .any(|module| {
                line.contains(&format!("No module named {module}"))
                    || line.contains(&format!("No module named '{module}'"))
            })
            || line.contains("command not found")
            || line.contains("is not installed")
    });
    match (report.exit_code, line) {
        (Some(127), None) => Some(format!("{program} is not on the node")),
        (Some(127 | 1), Some(line)) => Some(line.trim().to_string()),
        _ => None,
    }
}
