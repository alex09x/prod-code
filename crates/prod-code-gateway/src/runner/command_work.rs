/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The processes of a command, and what they have done, read from the operating system.
//!
//! A process belongs to the command when it is in the command's group or descends from it. A
//! command can also wait for work that others do, see [`SERVERS`] and [`BUILDERS`].

use std::collections::HashMap;

/// Programs that leave their work to a server, and what the server is called. While such a
/// program runs in the command, everything under its server counts as work of the command, also
/// what others asked for: a full compiler cache daemon makes this command wait for them.
const SERVERS: [(&str, &str); 5] = [
    ("sccache", "sccache"),
    ("docker", "dockerd"),
    // The kernel cuts a name after 15 bytes: containerd-shim-runc-v2.
    ("docker", "containerd-shim"),
    ("xcodebuild", "launchd_sim"),
    ("simctl", "launchd_sim"),
];

/// Build tools that wait for each other: for the lock of a build directory, and Mitts for a place
/// among the compilers of the whole machine. One without a child process of its own may be
/// waiting so, and then the work of the others counts.
const BUILDERS: [&str; 2] = ["mitts", "cargo"];

/// Only one byte in so many counts of what a process reads from the disk.
const READ_SHARE: u64 = 8;

/// CPU time and I/O.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Work {
    pub cpu_ms: u64,
    /// Written to the disk, written anywhere by a system call, and an eighth of what was read
    /// from the disk. ZFS counts what comes from its cache as read too, and a loop that starts a
    /// small program every second reads 50 KiB a second so. Other reads are left out.
    pub io_bytes: u64,
}

impl Work {
    fn since(self, before: Self) -> Self {
        Self {
            cpu_ms: self.cpu_ms.saturating_sub(before.cpu_ms),
            io_bytes: self.io_bytes.saturating_sub(before.io_bytes),
        }
    }
}

impl std::ops::AddAssign for Work {
    fn add_assign(&mut self, more: Self) {
        self.cpu_ms += more.cpu_ms;
        self.io_bytes += more.io_bytes;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Process {
    pid: i32,
    parent: i32,
    group: i32,
    /// The program: its name on Linux, its path on macOS.
    program: String,
    cpu_ms: u64,
}

impl Process {
    fn name(&self) -> &str {
        self.program.rsplit('/').next().unwrap_or_default()
    }
}

/// The processes of one moment.
struct Processes(HashMap<i32, Process>);

impl Processes {
    fn now() -> Self {
        list().into()
    }

    /// Whether `process` or one that it descends from is wanted.
    fn under(&self, process: &Process, wanted: impl Fn(&Process) -> bool) -> bool {
        let mut at = Some(process);
        // Bounded: the list is not quite one moment, so parents could form a ring.
        for _ in 0..64 {
            let Some(now) = at else { return false };
            if wanted(now) {
                return true;
            }
            at = self.0.get(&now.parent);
        }
        false
    }

    /// The processes of the command that `leader` leads.
    fn own(&self, leader: i32) -> Vec<&Process> {
        let ours = |p: &Process| p.pid == leader || p.group == leader;
        self.0.values().filter(|p| self.under(p, ours)).collect()
    }

    /// The processes that the command works with or waits for: its own, and those under a server
    /// or another build that one of them needs. A booted simulator is busy with itself all the
    /// time, so only the programs in it count, which are not of its runtime.
    fn working(&self, leader: i32) -> Vec<&Process> {
        let mut found = self.own(leader);
        let mut needed: Vec<&str> = SERVERS
            .iter()
            .filter(|(client, _)| found.iter().any(|p| p.name() == *client))
            .map(|(_, server)| *server)
            .collect();
        let childless = |p: &Process| !self.0.values().any(|other| other.parent == p.pid);
        let queued = |p: &&Process| BUILDERS.contains(&p.name()) && childless(p);
        if found.iter().any(queued) {
            needed.extend(BUILDERS);
        }
        if !needed.is_empty() {
            let served = |p: &&Process| {
                self.under(p, |at| needed.contains(&at.name()))
                    && !p.program.contains("/RuntimeRoot/")
                    && !found.iter().any(|own| own.pid == p.pid)
            };
            let more: Vec<&Process> = self.0.values().filter(served).collect();
            found.extend(more);
        }
        found
    }
}

impl From<Vec<Process>> for Processes {
    fn from(list: Vec<Process>) -> Self {
        Self(list.into_iter().map(|p| (p.pid, p)).collect())
    }
}

/// The processes of the command outside of its group, such as a server that a test has started
/// in a session of its own.
pub(super) fn outside_group(leader: u32) -> Vec<i32> {
    let leader = leader as i32;
    let all = Processes::now();
    let own = all.own(leader).into_iter();
    own.filter(|p| p.group != leader).map(|p| p.pid).collect()
}

pub(super) struct CommandWork {
    leader: i32,
    seen: HashMap<i32, Work>,
}

impl CommandWork {
    pub fn new(leader: u32) -> Self {
        Self {
            leader: leader as i32,
            seen: HashMap::new(),
        }
    }

    /// What was done for the command since the last call. The time of a process that ended in
    /// between is in its parent, which has waited for it.
    pub fn since_last(&mut self) -> Work {
        let mut seen = HashMap::new();
        let mut done = Work::default();
        for process in Processes::now().working(self.leader) {
            let now = work_of(process);
            done += now.since(self.seen.get(&process.pid).copied().unwrap_or_default());
            seen.insert(process.pid, now);
        }
        self.seen = seen;
        done
    }
}

#[cfg(target_os = "linux")]
fn list() -> Vec<Process> {
    // SAFETY: `sysconf` takes and returns plain integers.
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64;
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok())
        .filter_map(|pid| std::fs::read(format!("/proc/{pid}/stat")).ok())
        // The kernel may cut a name in the middle of a character.
        .filter_map(|stat| from_stat(&String::from_utf8_lossy(&stat), ticks))
        .collect()
}

#[cfg(not(target_os = "linux"))]
fn list() -> Vec<Process> {
    let output = std::process::Command::new("ps")
        .args(["-axo", "pid=,ppid=,pgid=,time=,comm="])
        .output();
    let text = output.map(|output| output.stdout).unwrap_or_default();
    String::from_utf8_lossy(&text)
        .lines()
        .filter_map(from_ps)
        .collect()
}

/// A line of `/proc/PID/stat`. The name is in parentheses and may contain any character.
#[cfg(any(target_os = "linux", test))]
fn from_stat(stat: &str, ticks: u64) -> Option<Process> {
    let (head, fields) = stat.rsplit_once(')')?;
    let (pid, name) = head.split_once('(')?;
    let fields: Vec<&str> = fields.split_whitespace().collect();
    // Fields 14 to 17 of the line: own time and that of children it has waited for.
    let spent: u64 = fields
        .get(11..15)?
        .iter()
        .filter_map(|field| field.parse::<u64>().ok())
        .sum();
    Some(Process {
        pid: pid.trim().parse().ok()?,
        parent: fields.get(1)?.parse().ok()?,
        group: fields.get(2)?.parse().ok()?,
        program: name.to_string(),
        cpu_ms: spent * 1000 / ticks,
    })
}

#[cfg(any(not(target_os = "linux"), test))]
fn from_ps(line: &str) -> Option<Process> {
    let mut rest = line;
    let mut field = || {
        let text = rest.trim_start();
        let (field, after) = text.split_once(char::is_whitespace)?;
        rest = after;
        Some(field)
    };
    let (pid, parent, group, time) = (field()?, field()?, field()?, field()?);
    Some(Process {
        pid: pid.parse().ok()?,
        parent: parent.parse().ok()?,
        group: group.parse().ok()?,
        program: rest.trim().to_string(),
        cpu_ms: ps_time_ms(time)?,
    })
}

/// `[[days-]hours:]minutes:seconds[.fraction]`.
#[cfg(any(not(target_os = "linux"), test))]
fn ps_time_ms(time: &str) -> Option<u64> {
    let (days, clock) = match time.split_once('-') {
        Some((days, clock)) => (days.parse::<u64>().ok()?, clock),
        None => (0, time),
    };
    let mut seconds = 0.0;
    for part in clock.split(':') {
        seconds = seconds * 60.0 + part.parse::<f64>().ok()?;
    }
    Some(days * 86_400_000 + (seconds * 1000.0) as u64)
}

/// What the process, and children it has waited for, have done so far.
#[cfg(not(target_os = "macos"))]
fn work_of(process: &Process) -> Work {
    let io = std::fs::read_to_string(format!("/proc/{}/io", process.pid)).unwrap_or_default();
    from_io(&io, process.cpu_ms)
}

/// The text of `/proc/PID/io`.
#[cfg(any(not(target_os = "macos"), test))]
fn from_io(io: &str, cpu_ms: u64) -> Work {
    let count = |name: &str| {
        let line = io.lines().find_map(|line| line.strip_prefix(name));
        line.and_then(|count| count.trim().parse::<u64>().ok())
            .unwrap_or(0)
    };
    let written = count("wchar:") + count("write_bytes:");
    Work {
        cpu_ms,
        io_bytes: written + count("read_bytes:") / READ_SHARE,
    }
}

/// What the process has done so far, and the CPU time of children it has waited for. macOS does
/// not add up the I/O of such children, and counts only what goes to the disk.
#[cfg(target_os = "macos")]
#[allow(deprecated)] // `libc` refers to another crate for the one clock call.
fn work_of(process: &Process) -> Work {
    // SAFETY: the struct has plain integers only, for which zero is a value.
    let mut usage: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let mut clock = libc::mach_timebase_info { numer: 1, denom: 1 };
    // SAFETY: the flavor names the struct that the pointer leads to. It stays as it is when the
    // process has ended or belongs to another user.
    unsafe {
        let buffer = (&raw mut usage).cast();
        libc::proc_pid_rusage(process.pid, libc::RUSAGE_INFO_V4, buffer);
        libc::mach_timebase_info(&mut clock);
    }
    let ticks = u128::from(usage.ri_child_user_time + usage.ri_child_system_time);
    let children_ms = ticks * u128::from(clock.numer) / u128::from(clock.denom.max(1)) / 1_000_000;
    Work {
        cpu_ms: process.cpu_ms + children_ms as u64,
        io_bytes: usage.ri_diskio_bytesread / READ_SHARE + usage.ri_logical_writes,
    }
}

#[cfg(test)]
#[path = "command_work_tests.rs"]
mod tests;
