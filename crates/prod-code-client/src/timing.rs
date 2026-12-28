/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use prod_code_mcp::sync::types::{SyncStageTracker, scope_sync_stage};
use std::env;
use std::sync::Arc;
use std::time::Duration;

#[cfg(test)]
mod tests;

/// Keep stdout reserved for the answer. The reporter runs independently of
/// the lookup, which can spend a long time walking a large local checkout.
pub async fn definition<F: Future>(tracker: Arc<SyncStageTracker>, lookup: F) -> F::Output {
    let watcher = tracker.clone();
    let _stop = report_until_done(Duration::from_secs(10), move |elapsed| {
        let stage = watcher
            .get()
            .unwrap_or("waiting for the definition from the gateway");
        eprintln!(
            "[prod-code def] {stage} ({}s elapsed). Check the node with `prod-code status`.",
            elapsed.as_secs()
        );
    });
    scope_sync_stage(tracker, lookup).await
}

fn report_until_done(
    first: Duration,
    report: impl Fn(Duration) + Send + 'static,
) -> std::sync::mpsc::Sender<()> {
    use std::sync::mpsc::{RecvTimeoutError, channel};
    let (stop, done) = channel();
    let start = std::time::Instant::now();
    let _ = std::thread::Builder::new()
        .name("definition-progress".into())
        .spawn(move || {
            let mut delay = first;
            while let Err(RecvTimeoutError::Timeout) = done.recv_timeout(delay) {
                report(start.elapsed());
                delay = Duration::from_secs(30);
            }
        });
    stop
}

/// Helper to connect, initialize, and execute a targeted LSP request against the remote gateway.
/// Phase timings for one part of an invocation, printed to stderr when `PROD_CODE_TIMING=1`.
/// `label` says which part, so the work before a query is reported separately from the query.
pub struct QueryTiming {
    enabled: bool,
    label: &'static str,
    start: std::time::Instant,
    last: std::time::Instant,
    phases: Vec<(&'static str, f64)>,
}

impl QueryTiming {
    pub fn new() -> Self {
        Self::labelled("query")
    }

    pub fn labelled(label: &'static str) -> Self {
        let now = std::time::Instant::now();
        Self {
            enabled: env::var_os("PROD_CODE_TIMING").is_some(),
            label,
            start: now,
            last: now,
            phases: Vec::new(),
        }
    }

    pub fn mark(&mut self, phase: &'static str) {
        if !self.enabled {
            return;
        }
        let now = std::time::Instant::now();
        self.phases
            .push((phase, (now - self.last).as_secs_f64() * 1000.0));
        self.last = now;
    }

    pub fn report(&self) {
        if !self.enabled {
            return;
        }
        let total = self.start.elapsed().as_secs_f64() * 1000.0;
        let parts: Vec<String> = self
            .phases
            .iter()
            .map(|(name, ms)| format!("{name}={ms:.1}ms"))
            .collect();
        let label = self.label;
        eprintln!("[timing] {label} total={total:.1}ms {}", parts.join(" "));
    }
}
