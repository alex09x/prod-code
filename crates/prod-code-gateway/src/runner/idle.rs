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
//! nothing keeps its command alive. The messages that keep the connection open do not count. A
//! process that only wakes up now and then does not count either: see [`Progress::idle`].

use super::command_work::{CommandWork, Work};
use prod_code_protocol::ExecIdle;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// I/O within the limit that is progress: 17 KiB/s for a limit of a minute.
const PROGRESS_IO_BYTES: u64 = 1024 * 1024;

pub(crate) struct IdleLimit {
    pub limit: Duration,
    /// Where the command works and builds, to know its compilers under a compiler cache daemon.
    pub places: Vec<PathBuf>,
}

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
    /// progress. CPU time is when it adds up to a hundredth of the limit, and I/O when it adds
    /// up to [`PROGRESS_IO_BYTES`].
    fn idle(&mut self, now: Instant, output: u64, done: Work) -> bool {
        self.work.cpu_ms += done.cpu_ms;
        self.work.io_bytes += done.io_bytes;
        let enough_cpu = (self.limit.as_millis() as u64 / 100).max(1);
        if output != self.output
            || self.work.cpu_ms >= enough_cpu
            || self.work.io_bytes >= PROGRESS_IO_BYTES
        {
            self.last = now;
            self.output = output;
            self.work = Work::default();
            return false;
        }
        now.duration_since(self.last) >= self.limit
    }
}

/// Watches one command.
pub(crate) struct IdleWatch {
    limit: Duration,
    output: Arc<AtomicU64>,
    idle: Arc<Notify>,
    task: tokio::task::JoinHandle<()>,
}

impl IdleWatch {
    pub fn start(leader: u32, idle: IdleLimit) -> Self {
        let limit = idle.limit;
        let output = Arc::new(AtomicU64::new(0));
        let notify = Arc::new(Notify::new());
        let task = tokio::spawn(watch(leader, idle, output.clone(), notify.clone()));
        Self {
            limit,
            output,
            idle: notify,
            task,
        }
    }

    pub fn printed(&self, bytes: usize) {
        self.output.fetch_add(bytes as u64, Ordering::Relaxed);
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

async fn watch(leader: u32, idle: IdleLimit, output: Arc<AtomicU64>, notify: Arc<Notify>) {
    let every = (idle.limit / 10).clamp(Duration::from_millis(100), Duration::from_secs(5));
    let mut places = Vec::new();
    for place in &idle.places {
        for path in [Some(place.clone()), std::fs::canonicalize(place).ok()] {
            places.extend(path.map(|path| path.to_string_lossy().into_owned()));
        }
    }
    places.sort();
    places.dedup();
    let mut work = CommandWork::new(leader, places);
    let mut progress = Progress::new(idle.limit, Instant::now());
    loop {
        tokio::time::sleep(every).await;
        // Reading a few hundred processes takes tens of milliseconds on a busy node.
        let read = tokio::task::spawn_blocking(move || {
            let done = work.since_last();
            (work, done)
        });
        let Ok((kept, done)) = read.await else { return };
        work = kept;
        if progress.idle(Instant::now(), output.load(Ordering::Relaxed), done) {
            notify.notify_one();
            return;
        }
    }
}

#[cfg(test)]
#[path = "idle_tests.rs"]
mod tests;
