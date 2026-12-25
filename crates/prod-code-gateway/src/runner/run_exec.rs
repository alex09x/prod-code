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

pub async fn run_exec(
    storage_root: &std::path::Path,
    metrics: &metrics::Metrics,
    workspace_manager: &WorkspaceManager,
    framed: &mut Framed<AnyStream, ProdCodeCodec>,
    req: ExecRequest,
) -> Result<()> {
    run_exec_with_ram(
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

pub async fn run_exec_with_ram(
    storage_root: &std::path::Path,
    metrics: &metrics::Metrics,
    workspace_manager: &WorkspaceManager,
    framed: &mut Framed<AnyStream, ProdCodeCodec>,
    req: ExecRequest,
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
    let fail = |error: String| ExecExit {
        exit_code: None,
        duration_ms: 0,
        server_workspace_root: workspace_str.clone(),
        timed_out: false,
        error: Some(error),
        usage: None,
        platform: Some(prod_code_protocol::platform()),
    };
    // Held while the command runs: no pruner takes the copy from under it (#1524).
    let _in_use = workspace::WorkspaceUse::enter(&workspace);
    if let Err(e) = std::fs::metadata(&workspace) {
        if let Some(diag) = format_volume_access_diagnostic(&workspace, &e) {
            framed.send(WireMessage::ExecExit(fail(diag))).await?;
            return Ok(());
        }
    }
    if !workspace.is_dir() {
        framed
            .send(WireMessage::ExecExit(fail(format!(
                "workspace {workspace_str} is not synced to this gateway"
            ))))
            .await?;
        return Ok(());
    }
    let Some((program, args)) = req.command.split_first() else {
        framed
            .send(WireMessage::ExecExit(fail("empty command".to_string())))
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
            .send(WireMessage::ExecExit(fail(format!(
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
                .send(WireMessage::ExecExit(fail(
                    "timeout_secs overflowed deadline calculation".to_string(),
                )))
                .await?;
            return Ok(());
        }
    };
    match check_node_disk_headroom(&workspace, storage_root) {
        DiskCheckOutcome::Refuse(err) => {
            framed.send(WireMessage::ExecExit(fail(err))).await?;
            return Ok(());
        }
        DiskCheckOutcome::Warn(warn) => {
            let _ = framed
                .send(WireMessage::ExecChunk(ExecChunk {
                    stderr: true,
                    data: Some(warn.into_bytes()),
                }))
                .await;
        }
        DiskCheckOutcome::Ok => {}
    }
    // Syncs that land after this are the client's newer text, which a restore leaves alone.
    let snapshot_started = Instant::now();
    let before = Arc::new(if req.pull_changes {
        let root = workspace.clone();
        // An empty "before" would make every existing file look created by the command, and a
        // rollback would remove them: without the snapshot the command does not run.
        match tokio::task::spawn_blocking(move || snapshot_tree(&root)).await {
            Ok(snapshot) => snapshot,
            Err(error) => {
                framed
                    .send(WireMessage::ExecExit(fail(format!(
                        "could not record the workspace before the command: {error}"
                    ))))
                    .await?;
                return Ok(());
            }
        }
    } else {
        TreeSnapshot::default()
    });
    // The files that are there before the command, so that those it creates are told apart: a
    // manifest probe deletes what the client lacks, but not what a command made (#1895).
    let paths_before: std::collections::BTreeSet<String> = if req.pull_changes {
        before.stamps.keys().cloned().collect()
    } else {
        let root = workspace.clone();
        tokio::task::spawn_blocking(move || workspace::present_paths(&root))
            .await
            .unwrap_or_default()
    };
    let _active_exec = req.pull_changes.then(|| {
        workspace::register_active_exec(
            &workspace,
            snapshot_started,
            Arc::new(before.stamps.clone()),
        )
    });

    let run_dir = match req.subdir.as_deref() {
        Some(sub)
            if !sub.is_empty() && !sub.starts_with('/') && !sub.split('/').any(|c| c == "..") =>
        {
            let target = workspace.join(sub);
            if let Err(e) = std::fs::metadata(&target) {
                if let Some(diag) = format_volume_access_diagnostic(&target, &e) {
                    framed.send(WireMessage::ExecExit(fail(diag))).await?;
                    return Ok(());
                }
            }
            if !target.is_dir() {
                framed
                    .send(WireMessage::ExecExit(fail(format!(
                        "working directory '{sub}' does not exist in workspace {workspace_str}"
                    ))))
                    .await?;
                return Ok(());
            }
            target
        }
        Some(sub) if !sub.is_empty() => {
            framed
                .send(WireMessage::ExecExit(fail(format!(
                    "invalid working directory '{sub}'"
                ))))
                .await?;
            return Ok(());
        }
        _ => workspace.clone(),
    };
    if let Some(message) = super::git_guidance::metadata_guidance(&req, &run_dir, &workspace) {
        framed
            .send(WireMessage::ExecChunk(ExecChunk {
                stderr: true,
                data: Some(message.as_bytes().to_vec()),
            }))
            .await?;
    }
    // A std child, reaped here with `wait4` so its resource use comes back with the exit
    // status (#180); tokio only gets the pipes. The gateway binary starts it through its exec
    // shim, so that the peak memory reported is the command's and not the gateway's (#255).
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
    // The cluster's secret credentials (token and TLS material) are never given to executed commands (#402, Phase 5.6).
    // Scrubbed AFTER request env is applied so that client requests cannot inject or read cluster secrets.
    cmd.scrub_cluster_secrets();
    // Own process group, so a timeout or client disconnect can take down the whole tree
    // (cargo -> test binary -> its helpers), not just the direct child.
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let given_path = super::missing_mitts::command_path(&cmd);
    let child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => {
            let err_msg = super::missing_mitts::spawn_error(
                &run_dir,
                &req.command,
                given_path.as_deref(),
                &e,
            );
            framed.send(WireMessage::ExecExit(fail(err_msg))).await?;
            return Ok(());
        }
    };
    tracing::info!(
        workspace = %workspace_str,
        command = %req.command.join(" "),
        "🛠️ [EXEC] started"
    );
    let idle_limit = (req.idle_timeout_secs > 0).then(|| {
        let target = req.env.iter().find(|(name, _)| name == "CARGO_TARGET_DIR");
        runner::idle::IdleLimit {
            limit: std::time::Duration::from_secs(req.idle_timeout_secs),
            places: std::iter::once(workspace.clone())
                .chain(ram_target.clone())
                .chain(target.map(|(_, dir)| run_dir.join(dir)))
                .collect(),
        }
    });
    let finished = runner::exec_stream::stream_exec(
        child,
        RunningEntry::start(&workspace, &req.command),
        framed,
        deadline,
        None,
        idle_limit,
    )
    .await?;
    let timed_out = finished.timed_out;
    let status = finished.status;
    let client_left = finished.client_left;
    if client_left {
        if req.pull_changes {
            let restored =
                restore_after_lost_client(workspace_manager, &workspace, before, snapshot_started)
                    .await;
            tracing::info!(
                workspace = %workspace_str,
                "🛠️ [EXEC] client left; command killed; {restored} file(s) it changed restored"
            );
        } else {
            tracing::info!(workspace = %workspace_str, "🛠️ [EXEC] client left; command killed");
        }
        return Ok(());
    }
    // The shim's report describes the command itself. There is none when the group was killed
    // on a timeout, and then `wait4` described only the shim, which had not reaped the command:
    // its exit stands in, its usage is not reported as the command's (#1483).
    let report_status = report.as_ref().and_then(exec_shim::ReportFile::read);
    let shim_raw_status = status;
    let had_report = report.is_some();
    drop(report);
    let (exit_code, usage, mut exec_err) =
        exec_shim::outcome(report_status, shim_raw_status, had_report, timed_out);
    let path = given_path.as_deref();
    super::missing_mitts::after_exit(&req.command, exit_code, timed_out, &mut exec_err, path);
    if exit_code == Some(254) {
        tracing::warn!(
            "exec command exited with 254; ensuring sccache server is running cleanly on host"
        );
        tokio::task::spawn_blocking(crate::shadow::ensure_sccache_server)
            .await
            .ok();
    }
    let duration_ms = start.elapsed().as_millis() as u64;
    tracing::info!(
        workspace = %workspace_str,
        command = %req.command.join(" "),
        exit_code = ?exit_code,
        timed_out,
        idle = finished.idle.is_some_and(|idle| idle.stopped),
        duration_ms,
        "🛠️ [EXEC] finished"
    );
    {
        let mut ev = metrics::Event::blank("exec");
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
        ev.command = req.command.join(" ");
        (ev.method, ev.compiler) = metrics::command_kind::exec_kind(metrics, &req.command);
        if ev.engine.is_empty() || ev.engine == "none" {
            ev.engine = metrics::engine_of_method(&ev.method).to_string();
        }
        ev.duration_ms = start.elapsed().as_millis() as u64;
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
    {
        let root = workspace.clone();
        let _ = tokio::task::spawn_blocking(move || {
            workspace::record_exec_created(&root, &paths_before)
        })
        .await;
    }
    crate::sync::artifact_target::record(&workspace, ram_target.as_deref(), &req.env);
    if let Some(idle) = finished.idle {
        framed.send(WireMessage::ExecIdle(idle)).await?;
    }
    framed
        .send(WireMessage::ExecExit(ExecExit {
            exit_code,
            duration_ms,
            server_workspace_root: workspace_str,
            timed_out,
            error: exec_err,
            usage,
            platform: Some(prod_code_protocol::platform()),
        }))
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests;
