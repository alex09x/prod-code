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
use std::os::unix::process::{CommandExt, ExitStatusExt};

#[test]
fn run_dir_is_the_subdir_only_when_it_is_a_real_directory_inside_the_workspace() {
    let ws = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(ws.path().join("crates/app")).unwrap();
    std::fs::write(ws.path().join("file.txt"), "x").unwrap();
    for (subdir, expected) in [
        (None, ""),
        (Some(""), ""),
        (Some("crates/app"), "crates/app"),
        (Some("crates"), "crates"),
        (Some("missing"), ""),
        (Some("file.txt"), ""),
        (Some("/tmp"), ""),
        (Some("crates/../crates"), ""),
        (Some(".."), ""),
    ] {
        assert_eq!(
            resolve_run_dir(ws.path(), subdir),
            ws.path().join(expected),
            "{subdir:?}"
        );
    }
}

#[test]
fn programs_are_found_on_the_path_only_when_they_are_files() {
    assert!(on_path("sh"));
    assert!(!on_path("no-such-program-on-any-node"));
}

#[test]
fn a_live_leader_is_killed_with_its_group() {
    let mut child = std::process::Command::new("sh")
        .args(["-c", "sleep 30 & wait"])
        .process_group(0)
        .spawn()
        .unwrap();
    kill_exec_group(child.id());
    let status = child.wait().unwrap();
    assert_eq!(status.signal(), Some(9));
}

/// After the leader exited, its descendants are still in its group, and that group is what is
/// signalled. The leader stays unreaped until then, as the stream keeps it (#1541, #1545).
#[test]
fn descendants_that_outlive_their_leader_are_killed_with_the_group() {
    let marks = tempfile::tempdir().unwrap();
    let pid_file = marks.path().join("descendant");
    let mut leader = std::process::Command::new("sh")
        .args([
            "-c",
            &format!("sleep 30 & echo $! > {}; exit 0", pid_file.display()),
        ])
        .process_group(0)
        .spawn()
        .unwrap();
    let pgid = leader.id();
    assert!(
        wait_for_exit(pgid as i32),
        "the leader exits and stays unreaped"
    );
    let descendant: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let alive = |pid: i32| {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    };
    assert!(alive(descendant), "the descendant outlives its leader");
    kill_exec_group(pgid);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while alive(descendant) {
        assert!(
            std::time::Instant::now() < deadline,
            "descendant {descendant} survived the group kill"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        leader.wait().unwrap().success(),
        "the leader is reaped after the kill"
    );
}

#[test]
fn waiting_leaves_the_exited_child_for_its_reaper() {
    // Reaped by `reap_with_usage` through its pid, which is what this test checks.
    #[allow(clippy::zombie_processes)]
    let child = std::process::Command::new("sh")
        .args(["-c", "exit 3"])
        .spawn()
        .unwrap();
    let pid = child.id() as i32;
    assert!(wait_for_exit(pid));
    // Still a zombie after the wait: its status is collected exactly once.
    let (raw, _usage) = exec_shim::reap_with_usage(pid).expect("a status");
    assert_eq!(std::process::ExitStatus::from_raw(raw).code(), Some(3));
    assert!(exec_shim::reap_with_usage(pid).is_none());
    assert!(!wait_for_exit(pid));
}

#[tokio::test]
async fn both_pipes_are_read_in_order_with_their_stream_flag() {
    let mut child = std::process::Command::new("sh")
        .args(["-c", "printf out; printf err >&2"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let (tx, mut rx) = rapidfire::mpsc::bounded(16);
    let readers = spawn_pipe_readers(&mut child, tx);
    assert_eq!(readers.len(), 2);
    for reader in readers {
        reader.await.unwrap();
    }
    let mut got = Vec::new();
    while let Ok(chunk) = rx.recv().await {
        got.push((chunk.stderr, chunk.data.unwrap()));
    }
    got.sort();
    assert_eq!(got, vec![(false, b"out".to_vec()), (true, b"err".to_vec())]);
    child.wait().unwrap();
    // A child without piped output has no readers.
    let mut quiet = std::process::Command::new("true").spawn().unwrap();
    let (tx, _rx) = rapidfire::mpsc::bounded(1);
    assert!(spawn_pipe_readers(&mut quiet, tx).is_empty());
    quiet.wait().unwrap();
}

#[test]
fn disk_headroom_on_a_missing_path_falls_back_to_the_storage_root() {
    let root = tempfile::tempdir().unwrap();
    let missing = root.path().join("no/such/workspace");
    // Whatever the free space of the machine, the outcome names the path it measured.
    match check_node_disk_headroom(&missing, root.path()) {
        DiskCheckOutcome::Ok => {}
        DiskCheckOutcome::Warn(w) => assert!(w.starts_with("[prod-code exec] WARNING: "), "{w}"),
        DiskCheckOutcome::Refuse(r) => {
            assert!(r.starts_with("refused: node "), "{r}");
            assert!(r.contains(&missing.display().to_string()), "{r}");
        }
    }
}

/// The refusal and the cluster status read one disk share: 4% free is refused, and the refusal
/// names the percent the status shows for the same reading (#2290).
#[test]
fn a_node_with_four_percent_free_is_refused_with_the_percent_status_shows() {
    let DiskCheckOutcome::Refuse(text) = disk_outcome(Some(40), Path::new("/work/shop"), "node-a")
    else {
        panic!("4% free is refused");
    };
    let status = prod_code_protocol::HostResources {
        storage_free_millis: Some(40),
        ..Default::default()
    };
    let percent = status.disk_free_percent().expect("a reading");
    assert_eq!(percent, 4);
    assert_eq!(status.pressure().as_deref(), Some("disk 4% free"));
    assert_eq!(text, "refused: node node-a has only 4% free on /work/shop");
}

/// 42.2 GB free on a 95%-used disk is 5% free: the former 5 GB floor and 95%-used clause do not
/// apply, so the run is not refused (#2290).
#[test]
fn five_percent_free_is_warned_not_refused() {
    match disk_outcome(Some(50), Path::new("/work/shop"), "node-a") {
        DiskCheckOutcome::Warn(w) => assert!(w.contains("5% free on node node-a"), "{w}"),
        DiskCheckOutcome::Refuse(r) => panic!("refused at 5% free: {r}"),
        DiskCheckOutcome::Ok => panic!("a soft warning is due from 5% to 10% free"),
    }
    assert!(matches!(
        disk_outcome(None, Path::new("/work/shop"), "node-a"),
        DiskCheckOutcome::Ok
    ));
}

/// The run is judged on the storage filesystem's reading, whatever the workspace path is: the
/// verdict for a workspace elsewhere is the one for the storage root (#2290).
#[test]
fn the_refusal_reads_the_storage_filesystem_not_the_workspace_path() {
    let root = tempfile::tempdir().unwrap();
    let expected = crate::memory::host_resources(root.path()).disk_free_percent();
    let percent_of = |outcome: DiskCheckOutcome| -> Option<u32> {
        match outcome {
            DiskCheckOutcome::Ok => None,
            DiskCheckOutcome::Warn(w) => Some(
                w.split("WARNING: ")
                    .nth(1)
                    .and_then(|t| t.split('%').next())
                    .and_then(|n| n.parse().ok())
                    .expect("a percent"),
            ),
            DiskCheckOutcome::Refuse(r) => Some(
                r.split("has only ")
                    .nth(1)
                    .and_then(|t| t.split('%').next())
                    .and_then(|n| n.parse().ok())
                    .expect("a percent"),
            ),
        }
    };
    // `/` may be another filesystem than the storage root: the reading still comes from the root.
    let elsewhere = percent_of(check_node_disk_headroom(Path::new("/"), root.path()));
    let beside = percent_of(check_node_disk_headroom(root.path(), root.path()));
    assert_eq!(elsewhere, beside);
    match expected {
        Some(p) if p < 10 => assert_eq!(beside, Some(p)),
        _ => assert_eq!(beside, None),
    }
}

#[test]
fn external_volume_access_denial_formats_actionable_tcc_diagnostic() {
    let external_ws = std::path::Path::new("/Volumes/data/workspace");
    let err = std::io::Error::from_raw_os_error(1);
    let diag = runner::format_volume_access_diagnostic(external_ws, &err).expect("diagnostic");
    assert!(diag.contains("macOS TCC (Privacy and Security -> Full Disk Access or Removable Volumes for prod-code-server)"));
    assert!(diag.contains("blocked access to the external volume"));
    assert!(diag.contains("recommends keeping gateway storage on the internal APFS volume or granting Full Disk Access to the gateway binary"));
}
