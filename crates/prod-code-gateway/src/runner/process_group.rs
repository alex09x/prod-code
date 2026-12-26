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
use tokio::io::AsyncReadExt;

pub const EXEC_DEFAULT_TIMEOUT_SECS: u64 = 3600;
pub const MAX_REMOTE_EXEC_TIMEOUT_SECS: u64 = 86400 * 7;
pub const MAX_JSON_LINE_BUFFER_BYTES: usize = 1024 * 1024;

/// Whether `program` is an executable file in a directory of `PATH`.
pub fn on_path(program: &str) -> bool {
    find_on_path(program).is_some()
}

/// Where `program` is in this process's `PATH`, the first directory that has it.
pub fn find_on_path(program: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

/// Blocks until the child `pid` has exited and leaves it unreaped (`WNOWAIT`): its zombie
/// keeps the PID, and with it the number of the group it leads, until its reaper collects it
/// (#1545). False when `pid` cannot be waited for.
pub fn wait_for_exit(pid: i32) -> bool {
    loop {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let got = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOWAIT,
            )
        };
        if got == 0 {
            return true;
        }
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return false;
        }
    }
}

/// Kills the command's process group and its leader. Called only while the leader is not
/// reaped: alive or a zombie, it holds its PID, so neither that PID nor the group's number can
/// belong to another process yet (#1545). The group is signalled after the leader exited too,
/// because descendants that outlived it may hold its pipes (#1541).
pub fn kill_exec_group(pid: u32) {
    // Signalled directly: a `kill` program spawned and waited for on the timeout path blocked
    // the runtime thread, and a missing one left the command running.
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return;
    };
    if pid <= 1 {
        return;
    }
    kill_all(&[-pid, pid]);
}

/// Kills the command as [`kill_exec_group`] does, and then what it runs outside of its group,
/// such as a server that a test has started in a session of its own. These are listed first,
/// because nothing ties them to the command once their parents are gone.
pub(crate) async fn kill_command(pid: u32) {
    let outside = tokio::task::spawn_blocking(move || super::command_work::outside_group(pid));
    let outside = outside.await.unwrap_or_default();
    kill_exec_group(pid);
    kill_all(&outside);
}

fn kill_all(targets: &[libc::pid_t]) {
    for &target in targets {
        // SAFETY: `kill` takes plain integers: PIDs above 1 and the negated group of a command.
        if unsafe { libc::kill(target, libc::SIGKILL) } != 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ESRCH) {
                tracing::warn!(target, %error, "could not kill the command");
            }
        }
    }
}

pub fn resolve_run_dir(workspace: &Path, subdir: Option<&str>) -> PathBuf {
    match subdir {
        Some(sub)
            if !sub.is_empty()
                && !sub.starts_with('/')
                && !sub.split('/').any(|c| c == "..")
                && workspace.join(sub).is_dir() =>
        {
            workspace.join(sub)
        }
        _ => workspace.to_path_buf(),
    }
}

pub fn spawn_pipe_readers(
    child: &mut std::process::Child,
    tx: rapidfire::mpsc::Sender<ExecChunk>,
) -> Vec<tokio::task::JoinHandle<()>> {
    let mut readers = Vec::new();
    if let Some(mut out) = child
        .stdout
        .take()
        .and_then(|o| tokio::process::ChildStdout::from_std(o).ok())
    {
        let tx = tx.clone();
        readers.push(tokio::spawn(async move {
            let mut buf = vec![0u8; 16 * 1024];
            while let Ok(n) = out.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                if tx
                    .send(ExecChunk {
                        stderr: false,
                        data: Some(buf[..n].to_vec()),
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }));
    }
    if let Some(mut err) = child
        .stderr
        .take()
        .and_then(|e| tokio::process::ChildStderr::from_std(e).ok())
    {
        let tx = tx.clone();
        readers.push(tokio::spawn(async move {
            let mut buf = vec![0u8; 16 * 1024];
            while let Ok(n) = err.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                if tx
                    .send(ExecChunk {
                        stderr: true,
                        data: Some(buf[..n].to_vec()),
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }));
    }
    readers
}

pub enum DiskCheckOutcome {
    Ok,
    Warn(String),
    Refuse(String),
}

/// Whether a run may start on this node, read from its storage filesystem: the reading the node
/// reports as its disk share, so the refusal and `prod-code cluster` cannot disagree (#2290).
pub fn check_node_disk_headroom(workspace: &Path, storage_root: &Path) -> DiskCheckOutcome {
    disk_outcome(
        crate::memory::storage_free_millis(storage_root),
        workspace,
        &get_hostname(),
    )
}

/// The verdict on a disk reading (thousandths free, `None` when unknown) for a run in `workspace`.
pub fn disk_outcome(
    free_millis: Option<u32>,
    workspace: &Path,
    hostname: &str,
) -> DiskCheckOutcome {
    let host = prod_code_protocol::HostResources {
        storage_free_millis: free_millis,
        ..Default::default()
    };
    let Some(percent) = host.disk_free_percent() else {
        return DiskCheckOutcome::Ok;
    };
    if host.storage_refused() {
        return DiskCheckOutcome::Refuse(format!(
            "refused: node {hostname} has only {percent}% free on {}",
            workspace.display()
        ));
    }
    if host.soft_disk_warning().is_some() {
        return DiskCheckOutcome::Warn(format!(
            "[prod-code exec] WARNING: {percent}% free on node {hostname}\n"
        ));
    }
    DiskCheckOutcome::Ok
}

#[cfg(test)]
mod tests;
