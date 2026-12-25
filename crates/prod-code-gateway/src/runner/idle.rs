/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The idle limit of a command (`ExecRequest::idle_timeout_secs`): the command is stopped when
//! nothing shows for that long that it makes progress.
//!
//! Progress is output, and CPU time or I/O of the command's processes, so a compiler that prints
//! nothing keeps its command alive. The messages that keep the connection open do not count, nor
//! does the little work of a process that waits: see [`ENOUGH_PER_SECOND`].

use super::command_work::{CommandWork, Work};
use prod_code_protocol::ExecIdle;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// The work that is progress, for each second of the limit. A script that waits for something
/// stays below it. `until curl -s localhost:1; do sleep 1; done` takes 7 ms of CPU time and
/// 46 KiB through system calls a second, for the libraries that curl loads. A process that logs a
/// line a second writes 4 KiB to the disk, and 20 KiB on macOS.
const ENOUGH_PER_SECOND: Work = Work {
    cpu_ms: 30,
    disk_bytes: 64 * 1024,
    call_bytes: 256 * 1024,
};

/// Work done since the last progress.
struct Progress {
    limit: Duration,
    last: Instant,
    output: u64,
    work: Work,
}

impl Progress {
    fn new(limit: Duration, now: Instant) -> Self {
        Self {
            limit,
            last: now,
            output: 0,
            work: Work::default(),
        }
    }

    /// Whether the command has made no progress for the limit. `output` is how much it has
    /// printed so far, `done` what its processes did since the last look. Any output is
    /// progress, and work is when it adds up to [`ENOUGH_PER_SECOND`].
    fn idle(&mut self, now: Instant, output: u64, done: Work) -> bool {
        self.work += done;
        let enough = |work: u64, a_second: u64| {
            u128::from(work) * 1000 >= u128::from(a_second) * self.limit.as_millis()
        };
        if output != self.output
            || enough(self.work.cpu_ms, ENOUGH_PER_SECOND.cpu_ms)
            || enough(self.work.disk_bytes, ENOUGH_PER_SECOND.disk_bytes)
            || enough(self.work.call_bytes, ENOUGH_PER_SECOND.call_bytes)
        {
            self.last = now;
            self.output = output;
            self.work = Work::default();
            return false;
        }
        now.duration_since(self.last) >= self.limit
    }
}

/// What the stream of the command tells its watch.
#[derive(Default)]
struct Printed {
    bytes: AtomicU64,
    /// Whether some of it is on its way to the client.
    sending: AtomicBool,
}

/// Until it is dropped, output is on its way to the client.
pub(crate) struct Sending<'a>(&'a Printed);

impl Drop for Sending<'_> {
    fn drop(&mut self) {
        self.0.sending.store(false, Ordering::Relaxed);
    }
}

/// Watches one command.
pub(crate) struct IdleWatch {
    limit: Duration,
    printed: Arc<Printed>,
    idle: Arc<Notify>,
    task: tokio::task::JoinHandle<()>,
}

impl IdleWatch {
    pub fn start(leader: u32, limit: Duration) -> Self {
        let printed = Arc::new(Printed::default());
        let idle = Arc::new(Notify::new());
        let task = tokio::spawn(watch(leader, limit, printed.clone(), idle.clone()));
        Self {
            limit,
            printed,
            idle,
            task,
        }
    }

    /// The command has printed this much. While it is being sent the command is not idle: a
    /// client that reads slowly keeps the pipe full, and the command waits for it.
    pub fn printed(&self, bytes: usize) -> Sending<'_> {
        self.printed
            .bytes
            .fetch_add(bytes as u64, Ordering::Relaxed);
        self.printed.sending.store(true, Ordering::Relaxed);
        Sending(&self.printed)
    }

    /// Returns when the command has been idle for the limit.
    pub async fn idle(&self) {
        self.idle.notified().await;
    }

    /// What the limit came to, for the client.
    pub fn report(&self, stopped: bool) -> ExecIdle {
        ExecIdle {
            limit_secs: self.limit.as_secs(),
            stopped,
        }
    }
}

impl Drop for IdleWatch {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn watch(leader: u32, limit: Duration, printed: Arc<Printed>, idle: Arc<Notify>) {
    let every = (limit / 10).clamp(Duration::from_millis(100), Duration::from_secs(5));
    let mut work = CommandWork::new(leader);
    let mut progress = Progress::new(limit, Instant::now());
    loop {
        tokio::time::sleep(every).await;
        // Reading a few hundred processes takes tens of milliseconds on a busy node.
        let read = tokio::task::spawn_blocking(move || {
            let done = work.since_last();
            (work, done)
        });
        let Ok((kept, done)) = read.await else { return };
        work = kept;
        let now = Instant::now();
        if printed.sending.load(Ordering::Relaxed) {
            progress.last = now;
        }
        if progress.idle(now, printed.bytes.load(Ordering::Relaxed), done) {
            idle.notify_one();
            return;
        }
    }
}

#[cfg(test)]
#[path = "idle_tests.rs"]
mod tests;
