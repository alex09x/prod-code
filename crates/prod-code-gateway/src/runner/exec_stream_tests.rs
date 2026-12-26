/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::*;

fn process_alive(pid: i32) -> bool {
    #[cfg(target_os = "linux")]
    if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat"))
        && let Some((_, fields)) = stat.rsplit_once(") ")
        && matches!(fields.split_whitespace().next(), Some("Z" | "X"))
    {
        return false;
    }
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(target_os = "linux")]
#[test]
fn process_liveness_distinguishes_a_zombie_from_a_running_child() {
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let pid = child.id() as i32;
    assert!(process_alive(pid));
    child.kill().unwrap();
    // WNOWAIT observes the exited child without reaping it, leaving a real zombie.
    let observed = wait_for_exit(pid);
    let still_alive = process_alive(pid);
    child.wait().unwrap();
    assert!(observed, "failed to observe child exit without reaping");
    assert!(!still_alive, "a zombie must not count as a live process");
    assert!(!process_alive(pid));
}

type Fixture = (
    tempfile::TempDir,
    Framed<tokio::net::TcpStream, ProdCodeCodec>,
    tokio::task::JoinHandle<Result<ExecCompletion>>,
);

async fn exec_fixture(command: &str, seconds: u64, structured: bool) -> Fixture {
    limited_fixture(command, seconds, structured, None).await
}

async fn limited_fixture(
    command: &str,
    seconds: u64,
    structured: bool,
    idle_limit: Option<Duration>,
) -> Fixture {
    use std::os::unix::process::CommandExt;
    let workspace = tempfile::tempdir().unwrap();
    // Little room in the sockets, so that a client that does not read holds the command up.
    let socket = || tokio::net::TcpSocket::new_v4().unwrap();
    let listener = socket();
    listener.set_send_buffer_size(64 * 1024).unwrap();
    listener.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let listener = listener.listen(1).unwrap();
    let client = socket();
    client.set_recv_buffer_size(64 * 1024).unwrap();
    let client = client
        .connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (server, _) = listener.accept().await.unwrap();
    let running = RunningEntry::start(workspace.path(), &[command.to_string()]);
    let command = command.to_string();
    let task = tokio::spawn(async move {
        let child = std::process::Command::new("sh")
            .args(["-c", &command])
            .process_group(0)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut framed = Framed::new(AnyStream::from(server), ProdCodeCodec::new());
        stream_exec(
            child,
            running,
            &mut framed,
            tokio::time::Instant::now() + Duration::from_secs(seconds),
            structured.then_some((RemoteExecLanguage::Rust, false)),
            idle_limit,
        )
        .await
    });
    (workspace, Framed::new(client, ProdCodeCodec::new()), task)
}

#[tokio::test]
async fn cancelled_unpolled_fixture_does_not_start_a_child() {
    let marks = tempfile::tempdir().unwrap();
    let pid_file = marks.path().join("pid");
    let command = format!("echo $$ > {}; sleep 30", pid_file.display());
    let (_workspace, _client, task) = exec_fixture(&command, 60, false).await;
    // Keep this current-thread runtime from polling the task while allowing an
    // incorrectly pre-spawned OS child time to write its PID.
    let deadline = std::time::Instant::now() + Duration::from_secs(1);
    while !pid_file.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let early_pid = std::fs::read_to_string(&pid_file)
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok());
    task.abort();
    let _ = task.await;
    if let Some(pid) = early_pid {
        kill_exec_group(pid);
        // The unpolled task dropped its Child without a waiter; reap the killed
        // leader even when this regression fires.
        let _ = exec_shim::reap_with_usage(pid as i32);
    }
    assert!(
        early_pid.is_none(),
        "a child was spawned before its task was polled"
    );
}

#[tokio::test]
async fn exec_completed_child_is_not_listed_while_inherited_pipes_are_open() {
    for structured in [false, true] {
        let (workspace, client, task) = exec_fixture("sleep 2 & exit 0", 5, structured).await;
        // The shell has exited, but its background child still owns both output pipes.
        tokio::time::sleep(Duration::from_millis(250)).await;
        let name = workspace.path().file_name().unwrap().to_string_lossy();
        let stale = running_commands().iter().any(|c| c.workspace == name);
        drop(client);
        let finished = tokio::time::timeout(Duration::from_secs(4), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(!stale, "a reaped shell is still listed as running");
        assert!(
            finished.client_left,
            "disconnect after child exit must still be observed"
        );
    }
}

#[tokio::test]
async fn exec_silent_child_answers_ping_and_preserves_exit_status() {
    for structured in [false, true] {
        let (_workspace, mut client, task) = exec_fixture("sleep 0.2; exit 7", 5, structured).await;
        client.send(WireMessage::Ping).await.unwrap();
        assert!(matches!(client.next().await, Some(Ok(WireMessage::Pong))));
        let finished = task.await.unwrap().unwrap();
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(
            std::process::ExitStatus::from_raw(finished.status.unwrap().0).code(),
            Some(7)
        );
        assert!(!finished.timed_out);
    }
}

#[tokio::test]
async fn exec_disconnected_silent_child_is_killed_and_unlisted() {
    for structured in [false, true] {
        let (workspace, mut client, task) = exec_fixture("sleep 30", 40, structured).await;
        client.send(WireMessage::Ping).await.unwrap();
        assert!(matches!(client.next().await, Some(Ok(WireMessage::Pong))));
        drop(client);
        let finished = tokio::time::timeout(Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(finished.client_left);
        let name = workspace.path().file_name().unwrap().to_string_lossy();
        assert!(!running_commands().iter().any(|c| c.workspace == name));
    }
}

/// Dropping the stream's future without a Disconnect still kills the process group (#1536).
#[tokio::test]
async fn exec_cancelled_stream_kills_its_process_group() {
    let marks = tempfile::tempdir().unwrap();
    let pid_file = marks.path().join("pid");
    let command = format!("echo $$ > {}; sleep 30", pid_file.display());
    let (_workspace, _client, task) = exec_fixture(&command, 60, false).await;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let pid = loop {
        if let Some(pid) = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|t| t.trim().parse::<i32>().ok())
        {
            break pid;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the child never started"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    task.abort();
    let _ = task.await;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while process_alive(pid) {
        assert!(
            std::time::Instant::now() < deadline,
            "process {pid} outlived its cancelled stream"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A process that left the group of its command, such as a test server in a session of its own,
/// ends with the command, whichever limit stopped it.
#[tokio::test]
async fn a_stopped_command_leaves_nothing_outside_of_its_group() {
    let second = Duration::from_secs(1);
    for (seconds, idle_limit) in [(1, None), (60, Some(second))] {
        let marks = tempfile::tempdir().unwrap();
        let pid_file = marks.path().join("pid");
        let command = format!(
            "perl -e 'setpgrp; exec @ARGV' sleep 300 & echo $! > {}; wait",
            pid_file.display()
        );
        let (_workspace, _client, task) =
            limited_fixture(&command, seconds, false, idle_limit).await;
        let finished = tokio::time::timeout(Duration::from_secs(20), task).await;
        let finished = finished.unwrap().unwrap().unwrap();
        assert!(finished.timed_out);
        let stopped = finished.idle.map(|idle| idle.stopped);
        assert_eq!(stopped, idle_limit.map(|_| true));
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        let pid = pid.trim().parse::<i32>().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while process_alive(pid) {
            assert!(
                std::time::Instant::now() < deadline,
                "process {pid} outlived its command"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// The pipe of the command is full while its client does not read. The command waits for the
/// client then and is not idle, however long it takes.
#[tokio::test]
async fn a_client_that_reads_late_does_not_make_its_command_idle() {
    let limit = Some(Duration::from_secs(1));
    let command = "head -c 8000000 /dev/zero";
    let (_workspace, mut client, task) = limited_fixture(command, 60, false, limit).await;
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(!task.is_finished(), "nothing held the command up");
    let mut received = 0;
    while let Some(Ok(message)) = client.next().await {
        if let WireMessage::ExecChunk(chunk) = message {
            received += chunk.data.map_or(0, |data| data.len());
        }
    }
    let finished = task.await.unwrap().unwrap();
    assert_eq!(finished.idle.map(|idle| idle.stopped), Some(false));
    assert_eq!(received, 8_000_000);
}

#[tokio::test]
async fn exec_deadline_still_bounds_inherited_pipes_after_child_exit() {
    for structured in [false, true] {
        let (_workspace, _client, task) = exec_fixture("sleep 2 & exit 7", 1, structured).await;
        let finished = tokio::time::timeout(Duration::from_secs(4), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(
            finished.timed_out,
            "the deadline was disabled after the direct child exited"
        );
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(
            std::process::ExitStatus::from_raw(finished.status.unwrap().0).code(),
            Some(7)
        );
    }
}

/// While the stream may still signal the group, its exited leader stays a zombie that holds
/// the PID and so the group's number; cancelling then kills the descendant and only after that
/// lets the leader be reaped (#1545, #1541).
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_exited_leader_holds_its_group_until_the_stream_lets_go() {
    let marks = tempfile::tempdir().unwrap();
    let pid_file = marks.path().join("pids");
    let command = format!("sleep 30 & echo $$ $! > {}; exit 0", pid_file.display());
    let (_workspace, _client, task) = exec_fixture(&command, 60, false).await;
    let state = |pid: i32| {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        stat.rsplit_once(')')?.1.trim_start().chars().next()
    };
    let alive = |pid: i32| {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let (leader, descendant) = loop {
        let pids: Vec<i32> = std::fs::read_to_string(&pid_file)
            .unwrap_or_default()
            .split_whitespace()
            .filter_map(|p| p.parse().ok())
            .collect();
        if let [leader, descendant] = pids[..] {
            break (leader, descendant);
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the command never started"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    while state(leader) != Some('Z') {
        assert!(
            std::time::Instant::now() < deadline,
            "leader {leader} was reaped while its stream still runs: {:?}",
            state(leader)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The descendant keeps the pipes open, so the stream drains on and the zombie stays.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        state(leader),
        Some('Z'),
        "the zombie holds the group's number"
    );
    task.abort();
    let _ = task.await;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while alive(descendant) || state(leader) == Some('Z') {
        assert!(
            std::time::Instant::now() < deadline,
            "descendant {descendant} alive {} or leader {leader} unreaped {:?}",
            alive(descendant),
            state(leader)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
