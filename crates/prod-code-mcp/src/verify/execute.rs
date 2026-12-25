/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::net::SocketAddr;
use std::path::Path;

use anyhow::{Result, anyhow};

use crate::exec::{TailBuffer, TimeLimits, run_remote_rooted};
use crate::verify::parse::selection::FilteredRun;
use crate::verify::parse::{event_of_line, parse_verification_output, relativize_diagnostics};
use crate::verify::plan::scoped::{ScopedVerification, plan_scoped};
use crate::verify::types::{IDLE_TIMEOUT, RunEvent, VerifyKind, VerifyReport};

pub async fn run_verify(
    remote: SocketAddr,
    root: &Path,
    project_hint: Option<&Path>,
    kind: VerifyKind,
    filter: Option<&str>,
    timeout_secs: u64,
) -> Result<VerifyReport> {
    run_verify_with(
        remote,
        root,
        project_hint,
        kind,
        filter,
        timeout_secs,
        &[],
        |_| {},
    )
    .await
}

/// [`run_verify`] with extra environment for the command (`RUST_BACKTRACE=1`) and every
/// [`RunEvent`] handed to `on_event` as its line arrives.
#[allow(clippy::too_many_arguments)]
pub async fn run_verify_with(
    remote: SocketAddr,
    root: &Path,
    project_hint: Option<&Path>,
    kind: VerifyKind,
    filter: Option<&str>,
    timeout_secs: u64,
    extra_env: &[(String, String)],
    on_event: impl FnMut(RunEvent),
) -> Result<VerifyReport> {
    let planned = plan_scoped(root, project_hint, kind, filter)?;
    run_planned(
        remote,
        root,
        planned,
        kind,
        filter,
        timeout_secs,
        extra_env,
        on_event,
    )
    .await
}

/// Runs a command that was planned already; `filter` is the test filter it carries.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_planned(
    remote: SocketAddr,
    root: &Path,
    planned: ScopedVerification,
    kind: VerifyKind,
    filter: Option<&str>,
    limits: impl Into<TimeLimits>,
    extra_env: &[(String, String)],
    mut on_event: impl FnMut(RunEvent),
) -> Result<VerifyReport> {
    let ScopedVerification {
        subdir,
        language,
        tools,
        command,
    } = planned;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut tail = TailBuffer::new(8 * 1024);
    let mut env = vec![
        ("CARGO_TERM_COLOR".to_string(), "never".to_string()),
        ("NO_COLOR".to_string(), "1".to_string()),
    ];
    env.extend(extra_env.iter().cloned());
    // Complete stdout lines become events as they arrive; a line split across chunks waits.
    let mut pending: Vec<u8> = Vec::new();
    // Streamed diagnostics name files the way the final report does (#1479).
    let server_root = std::sync::OnceLock::<String>::new();
    let outcome = run_remote_rooted(
        remote,
        root,
        subdir.as_deref(),
        command.clone(),
        env,
        limits,
        false,
        |root| {
            let _ = server_root.set(root.to_string());
        },
        |is_stderr, data| {
            if !is_stderr {
                pending.extend_from_slice(data);
                while let Some(end) = pending.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = pending.drain(..=end).collect();
                    if let Some(mut event) =
                        event_of_line(language, kind, String::from_utf8_lossy(&line).trim_end())
                    {
                        if let RunEvent::Diagnostic(diagnostic) = &mut event {
                            localize(
                                std::slice::from_mut(diagnostic),
                                server_root.get().map_or("", String::as_str),
                                subdir.as_deref(),
                            );
                        }
                        on_event(event);
                    }
                }
            }
            tail.push(data);
            if is_stderr {
                stderr.extend_from_slice(data);
            } else {
                stdout.extend_from_slice(data);
            }
        },
    )
    .await?;
    if let Some(err) = &outcome.exit.error {
        // The top-level message stays; the full rendering (`{:#}`) adds the command sent.
        return Err(anyhow!("command: {}", command.join(" "))
            .context(format!("remote {} failed to start: {err}", kind.label())));
    }
    let stdout = String::from_utf8_lossy(&stdout);
    let stderr = String::from_utf8_lossy(&stderr);

    let (mut diagnostics, fixes, benches, tests_passed, tests_failed, mut failures) =
        parse_verification_output(language, kind, &stdout, &stderr, &tools);
    localize(
        &mut diagnostics,
        &outcome.exit.server_workspace_root,
        subdir.as_deref(),
    );
    // A failed run on a mirror that lacks files the checkout has may fail for that reason:
    // `go test` reports `[setup failed]` for an embed pattern the omitted files matched, and the
    // streamed warning was not in the report (#2048).
    let failed = outcome.exit.timed_out || outcome.exit.exit_code != Some(0);
    if let Some(filter) = filter.filter(|filter| !filter.trim().is_empty())
        && kind == VerifyKind::Test
        && !outcome.exit.timed_out
    {
        let run = FilteredRun {
            language,
            tools: &tools,
            filter,
            succeeded: !failed,
            counted: tests_passed + tests_failed,
            stdout: &stdout,
            stderr: &stderr,
        };
        if let Some(no_match) = run.no_match() {
            diagnostics.insert(0, no_match);
        }
    }
    if failed && let Some(warning) = outcome.sync_warning() {
        diagnostics.insert(0, sync_diagnostic(warning));
    }
    if let Some(note) = outcome.idle.note() {
        let code = if outcome.idle.stopped() {
            IDLE_TIMEOUT
        } else {
            "idle-timeout-unsupported"
        };
        let mut diagnostic = sync_diagnostic(note);
        diagnostic.code = Some(code.to_string());
        diagnostics.insert(0, diagnostic);
    }
    // Whatever the result, a build on a copy that may be stale says so.
    if let Some(warning) = outcome.stale_mirror_warning() {
        diagnostics.insert(0, sync_diagnostic(warning));
    }
    for failure in &mut failures {
        let prefix = format!(
            "{}/",
            outcome.exit.server_workspace_root.trim_end_matches('/')
        );
        if prefix.len() > 1 {
            failure.output = failure.output.replace(&prefix, "");
        }
    }

    Ok(VerifyReport {
        kind,
        language: language.to_string(),
        command,
        exit_code: outcome.exit.exit_code,
        timed_out: outcome.exit.timed_out,
        duration_ms: outcome.exit.duration_ms,
        diagnostics,
        tests_passed,
        tests_failed,
        failures,
        tail: tail.text(),
        fixes,
        benches,
        usage: outcome.exit.usage,
        platform: outcome.exit.platform.clone(),
        executor: Some(outcome.executor.clone()),
    })
}

/// The mirror's omitted files as a warning of the report, ahead of the run's own diagnostics.
pub(crate) fn sync_diagnostic(warning: String) -> crate::verify::types::Diagnostic {
    crate::verify::types::Diagnostic {
        level: "warning".to_string(),
        code: Some("sync".to_string()),
        message: warning,
        file: None,
        line: None,
        column: None,
    }
}

/// Diagnostic paths as the checkout names them: the node's copy at `server_root`, and the
/// project `subdir` the command ran in, made relative to the checkout. The final report and
/// each streamed event go through it, so both name a file the same way (#1479).
pub(crate) fn localize(
    diagnostics: &mut [crate::verify::types::Diagnostic],
    server_root: &str,
    subdir: Option<&str>,
) {
    if let Some(sub) = subdir {
        let nested = format!("{}/{sub}", server_root.trim_end_matches('/'));
        relativize_diagnostics(diagnostics, &nested);
    }
    relativize_diagnostics(diagnostics, server_root);
    if let Some(subdir) = subdir {
        let subdir = Path::new(subdir);
        for diagnostic in diagnostics {
            if let Some(file) = diagnostic.file.as_mut() {
                let path = Path::new(file);
                if !path.is_absolute() && !path.starts_with(subdir) {
                    *file = subdir.join(path).to_string_lossy().replace('\\', "/");
                }
            }
        }
    }
}
