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
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::time::Duration;

fn processes(list: &[(i32, i32, i32, &str)]) -> Processes {
    let process = |&(pid, parent, group, program): &(i32, i32, i32, &str)| Process {
        pid,
        parent,
        group,
        program: program.to_string(),
        cpu_ms: 0,
    };
    list.iter().map(process).collect::<Vec<_>>().into()
}

fn pids(found: Vec<&Process>) -> Vec<i32> {
    let mut pids: Vec<i32> = found.iter().map(|p| p.pid).collect();
    pids.sort();
    pids
}

#[test]
fn a_command_has_its_group_and_its_descendants() {
    let all = processes(&[
        (10, 1, 10, "gateway"),
        (20, 10, 20, "sh"),
        (21, 20, 20, "cargo"),
        // A test server that made a group of its own, and what it runs.
        (22, 21, 22, "server"),
        (23, 22, 22, "worker"),
        // Left behind by a parent that ended.
        (24, 1, 20, "orphan"),
        (40, 10, 40, "ridx"),
    ]);
    assert_eq!(pids(all.own(20)), [20, 21, 22, 23, 24]);
    assert_eq!(pids(all.working(20)), [20, 21, 22, 23, 24]);
}

#[test]
fn a_server_works_for_the_command_while_a_client_of_it_runs() {
    let simulator = "/Library/Developer/CoreSimulator/Volumes/iOS/iOS 26.3.simruntime/Contents/Resources/RuntimeRoot/usr/libexec/logd";
    let app = "/Users/me/Library/Developer/CoreSimulator/Devices/1/data/Containers/Bundle/Application/2/My App.app/My App";
    let mut list = vec![
        (20, 10, 20, "sh"),
        (30, 1, 30, "sccache"),
        // A compiler for another command. The daemon starts no more than it has places for.
        (31, 30, 30, "rustc"),
        (50, 1, 50, "launchd_sim"),
        (51, 50, 51, simulator),
        (52, 50, 52, app),
        (60, 1, 60, "containerd-shim"),
        (61, 60, 61, "make"),
    ];
    assert_eq!(pids(processes(&list).working(20)), [20]);
    for (client, served) in [
        ("sccache", [30, 31]),
        ("/Applications/Xcode 26.app/usr/bin/xcodebuild", [50, 52]),
        ("docker", [60, 61]),
    ] {
        list.push((21, 20, 20, client));
        let expected = [[20, 21], served].concat();
        assert_eq!(pids(processes(&list).working(20)), expected, "{client}");
        assert_eq!(pids(processes(&list).own(20)), [20, 21], "{client}");
        list.pop();
    }
}

/// A build waits for the lock of another one, or for a place among the compilers of the machine.
/// Once it has work of its own, only that counts: a test that hangs is not helped by other builds.
#[test]
fn a_build_that_waits_for_other_builds_is_as_busy_as_they_are() {
    let mut list = vec![
        (20, 10, 20, "sh"),
        (21, 20, 20, "mitts"),
        (30, 10, 30, "cargo"),
        (31, 30, 30, "rustc"),
        (40, 10, 40, "node"),
    ];
    assert_eq!(pids(processes(&list).working(20)), [20, 21, 30, 31]);
    assert_eq!(pids(processes(&list).own(20)), [20, 21]);
    list.push((22, 21, 20, "app-1f2e"));
    assert_eq!(pids(processes(&list).working(20)), [20, 21, 22]);
}

#[test]
fn a_stat_line_is_read_past_a_name_with_spaces_and_parentheses() {
    let stat = "77 (a) b (c) S 5 6 7 0 -1 4194560 1 2 3 4 150 50 20 30 20 0 1 0 9";
    let read = from_stat(stat, 100).unwrap();
    assert_eq!((read.pid, read.parent, read.group), (77, 5, 6));
    assert_eq!(read.name(), "a) b (c");
    assert_eq!(read.cpu_ms, 2500);
}

#[test]
fn an_io_file_counts_what_is_written_and_a_part_of_what_the_disk_gave() {
    let io = "rchar: 10\nwchar: 20\nsyscr: 1\nsyscw: 2\nread_bytes: 4096\nwrite_bytes: 8192\ncancelled_write_bytes: 77\n";
    let read = Work {
        cpu_ms: 5,
        io_bytes: 4096 / 8 + 8192 + 20,
    };
    assert_eq!(from_io(io, 5), read);
    assert_eq!(from_io("", 0), Work::default());
}

#[test]
fn a_ps_line_is_read_with_its_time_and_program() {
    let read = from_ps("  501   1   77   1:02.50 /opt/my tools/bin/sccache").unwrap();
    assert_eq!((read.pid, read.parent, read.group), (501, 1, 77));
    assert_eq!((read.name(), read.cpu_ms), ("sccache", 62_500));
    assert_eq!(ps_time_ms("01:00:01"), Some(3_601_000));
    assert_eq!(ps_time_ms("2-00:00:00"), Some(172_800_000));
    assert_eq!(ps_time_ms("?"), None);
}

/// A real command in a group of its own, killed with everything in it at the end of the test.
struct Started(std::process::Child);

impl Started {
    fn new(shell: &Path, script: &str) -> Self {
        let mut command = std::process::Command::new(shell);
        command.args(["-c", script]).process_group(0);
        Self(command.spawn().unwrap())
    }

    fn work(&self) -> CommandWork {
        let mut work = CommandWork::new(self.0.id());
        work.since_last();
        work
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        super::super::kill_exec_group(self.0.id());
        self.0.wait().unwrap();
    }
}

/// The processes of this machine: a busy child and one that writes are seen, a sleeping one
/// does nothing. The kernel cuts the name of the busy one in the middle of a letter.
#[test]
fn work_of_real_processes_is_seen() {
    let dir = tempfile::tempdir().unwrap();
    let long_name = dir.path().join("проверка-имени");
    std::os::unix::fs::symlink("/bin/sh", &long_name).unwrap();
    let file = dir.path().join("written");
    let writes = format!(
        "perl -e '$| = 1; while (1) {{ print 0 x 100000; select undef, undef, undef, 0.05 }}' > '{}'",
        file.display()
    );
    let sh = Path::new("/bin/sh");
    let started = [
        Started::new(&long_name, "while :; do :; done"),
        Started::new(sh, "sleep 30"),
        Started::new(sh, &writes),
    ];
    let mut works = started.each_ref().map(Started::work);
    std::thread::sleep(Duration::from_millis(700));
    let [busy, asleep, writer] = works.each_mut().map(CommandWork::since_last);
    assert!(busy.cpu_ms > 0, "{busy:?}");
    assert_eq!(asleep, Work::default());
    assert!(writer.io_bytes > 0, "{writer:?}");
}

/// A client of the compiler cache does nothing itself: the daemon works, here for others only.
#[test]
fn work_of_a_real_daemon_counts_for_its_client() {
    let dir = tempfile::tempdir().unwrap();
    let sccache = dir.path().join("sccache");
    std::os::unix::fs::symlink("/bin/sh", &sccache).unwrap();
    let _daemon = Started::new(&sccache, "(while :; do :; done) & wait");
    let client = Started::new(&sccache, "sleep 30; :");
    let other = Started::new(Path::new("/bin/sh"), "sleep 30; :");
    let mut works = [&client, &other].map(Started::work);
    std::thread::sleep(Duration::from_millis(500));
    let [client, other] = works.each_mut().map(CommandWork::since_last);
    assert!(client.cpu_ms > 0, "{client:?}");
    assert_eq!(other, Work::default());
}
