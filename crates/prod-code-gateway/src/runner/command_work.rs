/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What the processes of a command have done, read from the operating system.
//!
//! A process belongs to the command when it is in the command's group or descends from it. A
//! compiler that sccache starts belongs to neither, because the sccache server is a daemon of
//! its own. While a client of sccache waits in the command, the compilers of that daemon that
//! name the command's directories count too.

use std::collections::HashMap;

const SCCACHE: &str = "sccache";

/// CPU time and I/O.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Work {
    pub cpu_ms: u64,
    pub io_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Process {
    pid: i32,
    parent: i32,
    group: i32,
    name: String,
    cpu_ms: u64,
    /// The command line, where the process list has it.
    command: Option<String>,
}

pub(super) struct CommandWork {
    leader: i32,
    /// Directories a compiler of this command names in its arguments or runs in.
    places: Vec<String>,
    seen: HashMap<i32, Work>,
}

impl CommandWork {
    pub fn new(leader: u32, places: Vec<String>) -> Self {
        Self {
            leader: leader as i32,
            places,
            seen: HashMap::new(),
        }
    }

    /// What the command's processes did since the last call. The time of a process that ended in
    /// between is in its parent, which has waited for it.
    pub fn since_last(&mut self) -> Work {
        let processes = list();
        let mut seen = HashMap::new();
        let mut done = Work::default();
        for process in members(&processes, self.leader, |p| self.names_a_place(p)) {
            let now = Work {
                cpu_ms: process.cpu_ms,
                io_bytes: io_bytes(process.pid),
            };
            let before = self.seen.get(&process.pid).copied().unwrap_or_default();
            done.cpu_ms += now.cpu_ms.saturating_sub(before.cpu_ms);
            done.io_bytes += now.io_bytes.saturating_sub(before.io_bytes);
            seen.insert(process.pid, now);
        }
        self.seen = seen;
        done
    }

    fn names_a_place(&self, process: &Process) -> bool {
        let proc = |file: &str| format!("/proc/{}/{file}", process.pid);
        let command = process.command.clone().unwrap_or_else(|| {
            let bytes = std::fs::read(proc("cmdline")).unwrap_or_default();
            String::from_utf8_lossy(&bytes).into_owned()
        });
        let cwd = std::fs::read_link(proc("cwd"))
            .map(|dir| dir.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.places
            .iter()
            .any(|place| names(&command, place) || names(&cwd, place))
    }
}

/// Whether `text` names the directory `place`, not another one whose name only begins like it.
fn names(text: &str, place: &str) -> bool {
    !place.is_empty()
        && text.match_indices(place).any(|(at, _)| {
            let next = text[at + place.len()..].chars().next();
            next.is_none_or(|c| matches!(c, '/' | '\0' | ' ' | ',' | ':' | '"' | '\''))
        })
}

/// The processes of the command that `leader` leads. `ours` says whether a compiler of the
/// sccache daemon works for this command.
fn members(processes: &[Process], leader: i32, ours: impl Fn(&Process) -> bool) -> Vec<&Process> {
    let by_pid: HashMap<i32, &Process> = processes.iter().map(|p| (p.pid, p)).collect();
    // Whether the process or one it descends from is wanted; `wanted` also gets its parent.
    let under = |process: &Process, wanted: &dyn Fn(&Process, Option<&Process>) -> bool| {
        let mut at = Some(process);
        // Bounded: the list is not one moment, so parents could form a ring.
        for _ in 0..64 {
            let Some(now) = at else { return false };
            let parent = by_pid.get(&now.parent).copied();
            if wanted(now, parent) {
                return true;
            }
            at = parent;
        }
        false
    };
    let own = |p: &Process| under(p, &|at, _| at.pid == leader || at.group == leader);
    let asks_cache = processes.iter().any(|p| p.name == SCCACHE && own(p));
    let cached = |p: &Process| {
        under(p, &|at, parent| {
            parent.is_some_and(|parent| parent.name == SCCACHE) && ours(at)
        })
    };
    processes
        .iter()
        .filter(|p| own(p) || asks_cache && cached(p))
        .collect()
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
        .filter_map(|pid| std::fs::read_to_string(format!("/proc/{pid}/stat")).ok())
        .filter_map(|stat| from_stat(&stat, ticks))
        .collect()
}

/// Every process with its own CPU time. Unlike on Linux, the time of finished children is not in
/// it, and there is no count of I/O.
#[cfg(not(target_os = "linux"))]
fn list() -> Vec<Process> {
    let output = std::process::Command::new("ps")
        .args(["-axo", "pid=,ppid=,pgid=,time=,command="])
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
        name: name.to_string(),
        cpu_ms: spent * 1000 / ticks,
        command: None,
    })
}

#[cfg(any(not(target_os = "linux"), test))]
fn from_ps(line: &str) -> Option<Process> {
    let mut rest = line;
    let mut field = || {
        let text = rest.trim_start();
        let (field, after) = text.split_once(char::is_whitespace)?;
        rest = after;
        Some(field.to_string())
    };
    let (pid, parent, group, time) = (field()?, field()?, field()?, field()?);
    let command = rest.trim().to_string();
    let program = command.split_whitespace().next().unwrap_or_default();
    Some(Process {
        pid: pid.parse().ok()?,
        parent: parent.parse().ok()?,
        group: group.parse().ok()?,
        name: program.rsplit('/').next().unwrap_or_default().to_string(),
        cpu_ms: ps_time_ms(&time)?,
        command: Some(command),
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

/// Bytes the process, and children it has waited for, read and wrote: through system calls and
/// from the disk. A mapped file counts only in the second.
fn io_bytes(pid: i32) -> u64 {
    std::fs::read_to_string(format!("/proc/{pid}/io"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.split_once(": "))
        .filter(|(name, _)| matches!(*name, "rchar" | "wchar" | "read_bytes" | "write_bytes"))
        .filter_map(|(_, count)| count.trim().parse::<u64>().ok())
        .sum()
}

#[cfg(test)]
#[path = "command_work_tests.rs"]
mod tests;
