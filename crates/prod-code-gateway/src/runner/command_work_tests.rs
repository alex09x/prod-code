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

fn process(pid: i32, parent: i32, group: i32, name: &str) -> Process {
    Process {
        pid,
        parent,
        group,
        name: name.to_string(),
        cpu_ms: 0,
        command: Some(name.to_string()),
    }
}

fn pids(processes: &[Process], leader: i32, ours: impl Fn(&Process) -> bool) -> Vec<i32> {
    members(processes, leader, ours)
        .iter()
        .map(|p| p.pid)
        .collect()
}

#[test]
fn a_command_has_its_group_its_descendants_and_its_compilers_under_sccache() {
    let mut processes = vec![
        process(10, 1, 10, "gateway"),
        process(20, 10, 20, "sh"),
        process(21, 20, 20, "cargo"),
        // A test server that made a group of its own.
        process(22, 21, 22, "server"),
        // Left behind by a parent that ended.
        process(23, 1, 20, "orphan"),
        process(30, 1, 30, "sccache"),
        process(31, 30, 30, "rustc"),
        process(32, 31, 30, "cc"),
        // A compiler of another command.
        process(33, 30, 30, "rustc"),
        process(40, 10, 40, "ridx"),
    ];
    let ours = |p: &Process| p.pid == 31;
    // The daemon compiles for another command of the same checkout.
    assert_eq!(pids(&processes, 20, ours), [20, 21, 22, 23]);
    processes.push(process(24, 21, 20, "sccache"));
    assert_eq!(pids(&processes, 20, ours), [20, 21, 22, 23, 31, 32, 24]);
}

#[test]
fn a_place_is_a_whole_directory_name() {
    let command = "rustc\0--out-dir\0/data/ws/target/debug/deps\0";
    assert!(names(command, "/data/ws"));
    assert!(names("/data/ws", "/data/ws"));
    assert!(!names(command, "/data/w"));
    assert!(!names("/data/ws-2/target", "/data/ws"));
    assert!(!names(command, ""));
}

#[test]
fn a_stat_line_is_read_past_a_name_with_spaces_and_parentheses() {
    let stat = "77 (a) b (c) S 5 6 7 0 -1 4194560 1 2 3 4 150 50 20 30 20 0 1 0 9";
    let read = from_stat(stat, 100).unwrap();
    assert_eq!((read.pid, read.parent, read.group), (77, 5, 6));
    assert_eq!(read.name, "a) b (c");
    assert_eq!(read.cpu_ms, 2500);
}

#[test]
fn a_ps_line_is_read_with_its_time_and_command() {
    let read = from_ps("  501   1   77   1:02.50 /usr/local/bin/sccache --serve").unwrap();
    assert_eq!((read.pid, read.parent, read.group), (501, 1, 77));
    assert_eq!((read.name.as_str(), read.cpu_ms), ("sccache", 62_500));
    assert_eq!(ps_time_ms("01:00:01"), Some(3_601_000));
    assert_eq!(ps_time_ms("2-00:00:00"), Some(172_800_000));
    assert_eq!(ps_time_ms("?"), None);
}

/// The processes of this machine: a busy child is seen, a sleeping one does nothing.
#[test]
fn work_of_real_processes_is_seen() {
    use std::os::unix::process::CommandExt;
    let start = |script: &str| {
        std::process::Command::new("sh")
            .args(["-c", script])
            .process_group(0)
            .spawn()
            .unwrap()
    };
    let mut busy = start("while :; do :; done");
    let mut asleep = start("sleep 30");
    let mut busy_work = CommandWork::new(busy.id(), Vec::new());
    let mut asleep_work = CommandWork::new(asleep.id(), Vec::new());
    busy_work.since_last();
    asleep_work.since_last();
    std::thread::sleep(std::time::Duration::from_millis(700));
    let (busy_done, asleep_done) = (busy_work.since_last(), asleep_work.since_last());
    for child in [&mut busy, &mut asleep] {
        super::super::kill_exec_group(child.id());
        child.wait().unwrap();
    }
    assert!(busy_done.cpu_ms > 0, "{busy_done:?}");
    assert_eq!(asleep_done, Work::default());
}
