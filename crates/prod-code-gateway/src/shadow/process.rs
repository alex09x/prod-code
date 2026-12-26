/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use prod_code_protocol::{ScrubSecrets, ShadowHypothesisResult};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::io::AsyncReadExt;

use super::staging::failed;
use super::tail_buffer::TailBuffer;
use super::types::{Ending, Job};

/// Spawns `cmd`, keeps the tail of its output, enforces the timeout and the cancel signal.
/// The command sees the gateway's filesystem (in place).
pub(crate) async fn run_child(
    cmd: tokio::process::Command,
    job: &Job,
    cancel: tokio::sync::watch::Receiver<bool>,
) -> ShadowHypothesisResult {
    run_child_in(cmd, job, cancel, false).await
}

/// [`run_child`]; `overlay` says the command saw the job's files over the workspace, so a
/// missing `mitts` is looked up in that view.
pub(crate) async fn run_child_in(
    mut cmd: tokio::process::Command,
    job: &Job,
    mut cancel: tokio::sync::watch::Receiver<bool>,
    overlay: bool,
) -> ShadowHypothesisResult {
    // The cluster's secret credentials (token and TLS material) are never given to executed commands (#402, Phase 5.6).
    cmd.scrub_cluster_secrets();
    // Overlay or in place, the hypothesis's own files decide whether the project names its
    // toolchain; the gateway's `RUSTUP_TOOLCHAIN` does not outrank it (#2042).
    if crate::runner::project_toolchain::yields_to_project(
        &job.workspace.join(&job.subdir),
        &job.workspace,
        &job.files,
        &job.env,
    ) {
        cmd.env_remove(crate::runner::project_toolchain::VARIABLE);
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    // Own process group, so the timeout and a client disconnect take down the whole tree.
    #[cfg(unix)]
    cmd.process_group(0);
    let start = Instant::now();
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => return failed(&job.name, format!("failed to start: {e}")),
    };
    let tail = Arc::new(Mutex::new(TailBuffer::new(job.tail_limit)));
    let mut readers = Vec::new();
    if let Some(out) = child.stdout.take() {
        readers.push(spawn_reader(out, Arc::clone(&tail)));
    }
    if let Some(err) = child.stderr.take() {
        readers.push(spawn_reader(err, Arc::clone(&tail)));
    }
    let ending = tokio::select! {
        status = child.wait() => Ending::Exited(status.ok()),
        _ = tokio::time::sleep(job.timeout) => Ending::TimedOut,
        _ = cancel.changed() => Ending::Cancelled,
    };
    let (status, timed_out, error) = match ending {
        Ending::Exited(status) => (status, false, None),
        Ending::TimedOut | Ending::Cancelled => {
            // tokio has not reaped it, so the PID is still that of the command.
            if let Some(pid) = child.id() {
                crate::runner::process_group::kill_command(pid).await;
            }
            let cancelled = matches!(ending, Ending::Cancelled);
            let error = cancelled.then(|| "cancelled: the client left".to_string());
            (child.wait().await.ok(), !cancelled, error)
        }
    };
    for reader in readers {
        let _ = reader.await;
    }
    let tail = tail.lock().unwrap_or_else(|e| e.into_inner());
    let exit_code = status.and_then(|s| s.code());
    // The wrapper (`sh`, `unshare`/`setpriv`, `env`) exits 127 when it cannot find `mitts`.
    let mut error = error;
    let path = crate::runner::missing_mitts::env_path(&job.env);
    let in_view = |file: &std::path::Path| {
        super::overlay_path::executable_in_view(&job.workspace, &job.files, file)
    };
    let executable: &dyn Fn(&std::path::Path) -> bool = if overlay {
        &in_view
    } else {
        &crate::runner::missing_mitts::is_executable_file
    };
    crate::runner::missing_mitts::after_exit_in(
        &job.argv,
        exit_code,
        timed_out,
        &mut error,
        path.as_deref(),
        executable,
    );
    ShadowHypothesisResult {
        name: job.name.clone(),
        exit_code,
        duration_ms: start.elapsed().as_millis() as u64,
        timed_out,
        error,
        output_tail: Some(tail.to_output()),
        output_len: tail.total,
    }
}

pub(crate) fn spawn_reader<R>(
    mut reader: R,
    tail: Arc<Mutex<TailBuffer>>,
) -> tokio::task::JoinHandle<()>
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match reader.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => tail
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(&buf[..n]),
            }
        }
    })
}
