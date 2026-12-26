/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use crate::*;

pub async fn run_remote_exec(
    storage_root: &std::path::Path,
    metrics: &metrics::Metrics,
    workspace_manager: &WorkspaceManager,
    framed: &mut Framed<AnyStream, ProdCodeCodec>,
    req: RemoteExecRequest,
) -> Result<()> {
    run_remote_exec_with_ram(
        storage_root,
        metrics,
        workspace_manager,
        framed,
        req,
        false,
        None,
    )
    .await
}

pub async fn run_remote_exec_with_ram(
    storage_root: &std::path::Path,
    metrics: &metrics::Metrics,
    workspace_manager: &WorkspaceManager,
    framed: &mut Framed<AnyStream, ProdCodeCodec>,
    req: RemoteExecRequest,
    build_cache_ram: bool,
    build_cache_dir: Option<&std::path::Path>,
) -> Result<()> {
    let start = Instant::now();
    let workspace = workspace::server_workspace_path(
        storage_root,
        &req.client_workspace_root,
        req.base_workspace_name.as_deref(),
    );
    let workspace_str = workspace.to_string_lossy().to_string();
    let fail = |error: String| RemoteExecResult {
        exit_code: None,
        duration_ms: 0,
        server_workspace_root: workspace_str.clone(),
        timed_out: false,
        error: Some(error),
        usage: None,
        platform: Some(prod_code_protocol::platform()),
        diagnostics: Vec::new(),
        tests_passed: 0,
        tests_failed: 0,
        tests_skipped: 0,
        test_failures: Vec::new(),
        benches: Vec::new(),
    };

    // Held while the command runs: no pruner takes the copy from under it (#1524).
    let _in_use = workspace::WorkspaceUse::enter(&workspace);
    if let Err(e) = std::fs::metadata(&workspace) {
        if let Some(diag) = format_volume_access_diagnostic(&workspace, &e) {
            framed
                .send(WireMessage::RemoteExecResult(fail(diag)))
                .await?;
            return Ok(());
        }
    }
    if !workspace.is_dir() {
        framed
            .send(WireMessage::RemoteExecResult(fail(format!(
                "workspace {workspace_str} is not synced to this gateway"
            ))))
            .await?;
        return Ok(());
    }

    let argv = match super::remote_exec_argv::remote_exec_argv(
        &req,
        &resolve_run_dir(&workspace, req.subdir.as_deref()),
        &workspace,
    ) {
        Ok(argv) => argv,
        Err(error) => {
            framed
                .send(WireMessage::RemoteExecResult(fail(error.to_string())))
                .await?;
            return Ok(());
        }
    };
    let Some((program, args)) = argv.split_first() else {
        framed
            .send(WireMessage::RemoteExecResult(fail(
                "empty command".to_string(),
            )))
            .await?;
        return Ok(());
    };

    let timeout_secs = if req.timeout_secs == 0 {
        EXEC_DEFAULT_TIMEOUT_SECS
    } else {
        req.timeout_secs
    };
    if timeout_secs > MAX_REMOTE_EXEC_TIMEOUT_SECS {
        framed
            .send(WireMessage::RemoteExecResult(fail(format!(
                "timeout_secs ({timeout_secs}) exceeds maximum allowed ({MAX_REMOTE_EXEC_TIMEOUT_SECS})"
            ))))
            .await?;
        return Ok(());
    }
    let timeout = std::time::Duration::from_secs(timeout_secs);
    let deadline = match tokio::time::Instant::now().checked_add(timeout) {
        Some(d) => d,
        None => {
            framed
                .send(WireMessage::RemoteExecResult(fail(
                    "timeout_secs overflowed deadline calculation".to_string(),
                )))
                .await?;
            return Ok(());
        }
    };

    match check_node_disk_headroom(&workspace, storage_root) {
        DiskCheckOutcome::Refuse(err) => {
            framed
                .send(WireMessage::RemoteExecResult(fail(err)))
                .await?;
            return Ok(());
        }
        DiskCheckOutcome::Warn(warn) => {
            let _ = framed
                .send(WireMessage::RemoteExecStream(RemoteExecStream::Chunk(
                    ExecChunk {
                        stderr: true,
                        data: Some(warn.into_bytes()),
                    },
                )))
                .await;
        }
        DiskCheckOutcome::Ok => {}
    }

    let snapshot_started = Instant::now();
    let before = Arc::new(if req.pull_changes {
        let root = workspace.clone();
        // An empty "before" would make every existing file look created by the command, and a
        // rollback would remove them: without the snapshot the command does not run.
        match tokio::task::spawn_blocking(move || snapshot_tree(&root)).await {
            Ok(snapshot) => snapshot,
            Err(error) => {
                framed
                    .send(WireMessage::RemoteExecResult(fail(format!(
                        "could not record the workspace before the command: {error}"
                    ))))
                    .await?;
                return Ok(());
            }
        }
    } else {
        TreeSnapshot::default()
    });
    let _active_exec = req.pull_changes.then(|| {
        workspace::register_active_exec(
            &workspace,
            snapshot_started,
            Arc::new(before.stamps.clone()),
        )
    });

    if let Some(sub) = req.subdir.as_deref() {
        if !sub.is_empty() && !sub.starts_with('/') && !sub.split('/').any(|c| c == "..") {
            let target = workspace.join(sub);
            if let Err(e) = std::fs::metadata(&target) {
                if let Some(diag) = format_volume_access_diagnostic(&target, &e) {
                    framed
                        .send(WireMessage::RemoteExecResult(fail(diag)))
                        .await?;
                    return Ok(());
                }
            }
        }
    }
    let run_dir = resolve_run_dir(&workspace, req.subdir.as_deref());

    let ram_target = resolve_ram_build_cache(&workspace, build_cache_ram, build_cache_dir);
    let _ram_lease = ram_target.as_deref().map(RamBuildLease::acquire);
    let (mut cmd, report) = exec_shim::command(program);
    cmd.args(args)
        .current_dir(&run_dir)
        .envs(polyglot_compiler_cache_env(
            &workspace,
            on_path("ccache"),
            ram_target.as_deref(),
        ))
        .envs(req.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    super::project_toolchain::defer_to_project_toolchain(&mut cmd, &run_dir, &workspace, &req.env);

    cmd.scrub_cluster_secrets();
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let given_path = super::missing_mitts::command_path(&cmd);
    let child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            let err_msg =
                super::missing_mitts::spawn_error(&run_dir, &argv, given_path.as_deref(), &e);
            framed
                .send(WireMessage::RemoteExecResult(fail(err_msg)))
                .await?;
            return Ok(());
        }
    };

    tracing::info!(
        workspace = %workspace_str,
        command = %argv.join(" "),
        language = ?req.language,
        "🛠️ [REMOTE_EXEC] started"
    );
    let finished = runner::exec_stream::stream_exec(
        child,
        RunningEntry::start(&workspace, &argv),
        framed,
        deadline,
        Some((
            req.language,
            req.format == RemoteExecFormat::Json
                || matches!(
                    req.command,
                    RemoteExecCommand::Test | RemoteExecCommand::Bench
                ),
        )),
        None,
    )
    .await?;
    let timed_out = finished.timed_out;
    let status = finished.status;
    let client_left = finished.client_left;
    let mut accumulator = finished.accumulator;
    if client_left {
        if req.pull_changes {
            let restored =
                restore_after_lost_client(workspace_manager, &workspace, before, snapshot_started)
                    .await;
            tracing::info!(
                workspace = %workspace_str,
                "🛠️ [REMOTE_EXEC] client left; command killed; {restored} file(s) it changed restored"
            );
        } else {
            tracing::info!(workspace = %workspace_str, "🛠️ [REMOTE_EXEC] client left; command killed");
        }
        return Ok(());
    }

    if req.format == RemoteExecFormat::Json
        || matches!(
            req.command,
            RemoteExecCommand::Test | RemoteExecCommand::Bench
        )
    {
        let _ = accumulator.flush(req.language, framed).await;
    }

    let report_status = report.as_ref().and_then(exec_shim::ReportFile::read);
    let shim_raw_status = status;
    let had_report = report.is_some();
    drop(report);
    // Killed on a timeout, the shim wrote no report and its own usage is not reported (#1483).
    let (exit_code, usage, mut exec_err) =
        exec_shim::outcome(report_status, shim_raw_status, had_report, timed_out);
    let path = given_path.as_deref();
    super::missing_mitts::after_exit(&argv, exit_code, timed_out, &mut exec_err, path);

    if exit_code == Some(254) {
        tokio::task::spawn_blocking(crate::shadow::ensure_sccache_server)
            .await
            .ok();
    }

    let duration_ms = start.elapsed().as_millis() as u64;
    tracing::info!(
        workspace = %workspace_str,
        command = %argv.join(" "),
        exit_code = ?exit_code,
        timed_out,
        duration_ms,
        "🛠️ [REMOTE_EXEC] finished"
    );

    {
        let mut ev = metrics::Event::blank("remote_exec");
        ev.agent = req
            .client_agent
            .clone()
            .unwrap_or_else(|| "unknown".to_string());
        ev.host = req
            .client_host
            .clone()
            .unwrap_or_else(|| "unknown".to_string());
        ev.workspace = workspace
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        ev.command = argv.join(" ");
        ev.method = metrics::command_method(&ev.command);
        ev.engine = req.language.as_str().to_string();
        if metrics::is_compilation_command(&ev.command) {
            ev.compiler = metrics.resolve_compiler(&ev.command);
        }
        ev.duration_ms = duration_ms;
        ev.exit_code = exit_code;
        ev.ok = exit_code == Some(0) && exec_err.is_none();
        if !ev.ok {
            let detail = exec_err
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_else(|| ev.command.clone());
            ev.error_class = Some(metrics::classify_error(&detail, exit_code).to_string());
        }
        metrics.record(ev);
    }

    if req.pull_changes {
        let files = send_exec_changes_and_recover(
            workspace_manager,
            &workspace,
            &workspace_str,
            Arc::clone(&before),
            snapshot_started,
            framed,
        )
        .await?;
        if !files.is_empty() {
            refresh_engines(workspace_manager, &workspace, &files).await;
        }
    }

    framed
        .send(WireMessage::RemoteExecResult(RemoteExecResult {
            exit_code,
            duration_ms,
            server_workspace_root: workspace_str,
            timed_out,
            error: exec_err,
            usage,
            platform: Some(prod_code_protocol::platform()),
            diagnostics: accumulator.diagnostics,
            tests_passed: accumulator.tests_passed,
            tests_failed: accumulator.tests_failed,
            tests_skipped: accumulator.tests_skipped,
            test_failures: accumulator.test_failures,
            benches: accumulator.benches,
        }))
        .await?;

    Ok(())
}

#[cfg(test)]
mod tests;
