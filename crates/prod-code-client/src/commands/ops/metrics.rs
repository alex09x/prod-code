/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use anyhow::Result;
use prod_code_protocol::{MetricsResponse, QueryMetric};
use std::collections::BTreeMap;
use std::net::SocketAddr;

/// Agent, host, workspace and method.
type Key = (String, String, String, String);

/// The queries of one [`Key`] on all nodes.
#[derive(Default)]
struct Row {
    count: u64,
    errors: u64,
    /// Answers given before the engine was ready, and the empty ones.
    early: u64,
    early_empty: u64,
    /// How many took how many milliseconds.
    times: BTreeMap<u64, u64>,
}

impl Row {
    fn add(&mut self, query: &QueryMetric) {
        self.count += query.count;
        self.errors += query.errors;
        self.early += query.before_ready;
        self.early_empty += query.empty_before_ready;
        // A node that does not send its times: the median and all before it, then the 95th
        // percentile, and the slowest one.
        let half = (query.count / 2 + 1).min(query.count);
        let last = (query.count - half).min(1);
        let guess = [
            (query.p50_ms, half),
            (query.p95_ms, query.count - half - last),
            (query.max_ms, last),
        ];
        let times = match query.times.is_empty() {
            true => &guess[..],
            false => &query.times[..],
        };
        for (ms, count) in times {
            *self.times.entry(*ms).or_default() += count;
        }
    }

    /// The time that `share` of the queries took at most.
    fn percentile(&self, share: f64) -> u64 {
        let total: u64 = self.times.values().sum();
        let mut before = (total.saturating_sub(1) as f64 * share).round() as u64;
        for (ms, count) in &self.times {
            if before < *count {
                return *ms;
            }
            before -= count;
        }
        0
    }
}

/// The queries of every node, those of one agent, host, workspace and method together.
fn rows(nodes: &[MetricsResponse]) -> BTreeMap<Key, Row> {
    let mut rows: BTreeMap<Key, Row> = BTreeMap::new();
    for query in nodes.iter().flat_map(|node| &node.queries) {
        let key = (
            query.agent.clone(),
            query.host.clone(),
            query.workspace.clone(),
            query.method.clone(),
        );
        rows.entry(key).or_default().add(query);
    }
    rows
}

/// Display aggregated metrics from cluster nodes over a time window.
pub async fn run_metrics(nodes: &[SocketAddr], since: u64, json: bool) -> Result<()> {
    let mut all = Vec::new();
    for node in nodes {
        match prod_code_mcp::cluster::node_metrics(*node, since).await {
            Ok(m) => all.push(m),
            Err(e) => eprintln!("{node}: {e}"),
        }
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&all)?);
        return Ok(());
    }
    let window = if since == 0 {
        "all in memory".to_string()
    } else {
        format!("last {}h{:02}m", since / 3600, (since % 3600) / 60)
    };
    println!("⚡ prod-code usage ({window}, {} node(s))", all.len());
    println!("────────────────────────────────────────────────────────────────────────");
    let rows = rows(&all);
    if rows.is_empty() {
        println!("no queries in the window");
    } else {
        println!(
            "{:<12} {:<18} {:<28} {:<34} {:>7} {:>5} {:>7} {:>7} {:>11}",
            "agent", "host", "workspace", "method", "count", "err", "p50ms", "p95ms", "early/empty"
        );
        for ((agent, host, ws, method), row) in &rows {
            println!(
                "{:<12} {:<18} {:<28} {:<34} {:>7} {:>5} {:>7} {:>7} {:>11}",
                truncate(agent, 12),
                truncate(host, 18),
                truncate(ws, 28),
                truncate(method.trim_start_matches("textDocument/"), 34),
                row.count,
                row.errors,
                row.percentile(0.5),
                row.percentile(0.95),
                early_before_ready(row.early, row.early_empty)
            );
        }
        println!(
            "early/empty: answers from an index given while the engine was loading, indexing or not saying, and how many of them were empty; such an empty answer is not proven final"
        );
    }
    let mut execs: Vec<_> = all.iter().flat_map(|m| m.execs.iter().cloned()).collect();
    if !execs.is_empty() {
        execs.sort_by_key(|e| std::cmp::Reverse(e.total_ms));
        println!("────────────────────────────────────────────────────────────────────────");
        println!(
            "{:<12} {:<18} {:<28} {:<40} {:>5} {:>4} {:>8}",
            "agent", "host", "workspace", "command", "runs", "fail", "total s"
        );
        for e in execs.iter().take(30) {
            println!(
                "{:<12} {:<18} {:<28} {:<40} {:>5} {:>4} {:>8.1}",
                truncate(&e.agent, 12),
                truncate(&e.host, 18),
                truncate(&e.workspace, 28),
                truncate(&e.command, 40),
                e.count,
                e.failures,
                e.total_ms as f64 / 1000.0
            );
        }
    }
    println!("────────────────────────────────────────────────────────────────────────");
    for m in &all {
        println!(
            "{:<22} syncs {:>5}  files {:>7}  {:>8.1} MB  events in memory {}",
            m.node,
            m.sync_rounds,
            m.sync_files,
            m.sync_bytes as f64 / 1_048_576.0,
            m.events_in_memory
        );
        if let Some(snap) = m.snapshots.last() {
            let cpu_str = snap
                .cpu_usage_pct()
                .map(|p| format!("{p:.1}%"))
                .unwrap_or_else(|| "-".to_string());
            let rss_str = snap
                .process_rss_bytes
                .map(|b| format!("{:.0} MB", b as f64 / 1_048_576.0))
                .unwrap_or_else(|| "-".to_string());
            let disk_str = snap
                .storage_free_millis
                .map(|m| format!("{}% free", m / 10))
                .unwrap_or_else(|| "-".to_string());
            println!(
                "  snapshot: CPU {cpu_str} | RSS {rss_str} | Disk {disk_str} | Sessions {} | Workspaces {} | Engines {}",
                snap.active_sessions, snap.workspace_count, snap.engine_count
            );
        }
        if let Some(ref inv) = m.inventory {
            let engines_str: Vec<String> = inv
                .engines
                .iter()
                .filter(|e| e.available)
                .map(|e| {
                    if let Some(tc) = e.toolchains.first() {
                        let short_ver = tc.version.split_whitespace().nth(1).unwrap_or(&tc.version);
                        format!("{}:{}", e.engine, short_ver)
                    } else {
                        e.engine.clone()
                    }
                })
                .collect();
            if !engines_str.is_empty() {
                println!("  toolchains: {}", engines_str.join(", "));
            }
        }
    }
    Ok(())
}

/// "12/9" for twelve answers given before the engine was ready, nine of them empty; "-" for none.
fn early_before_ready(early: u64, empty: u64) -> String {
    if early == 0 {
        "-".to_string()
    } else {
        format!("{early}/{empty}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(count: u64, p50: u64, p95: u64, max: u64, times: &[(u64, u64)]) -> MetricsResponse {
        serde_json::from_value(serde_json::json!({
            "node": "n", "since_secs": 60, "events_in_memory": 0, "execs": [],
            "sync_rounds": 0, "sync_files": 0, "sync_bytes": 0,
            "queries": [{ "agent": "a", "host": "h", "workspace": "w", "method": "m",
                "count": count, "errors": 1, "p50_ms": p50, "p95_ms": p95, "max_ms": max,
                "before_ready": 2, "empty_before_ready": 1, "times": times }]
        }))
        .unwrap()
    }

    fn middle_and_end(nodes: &[MetricsResponse]) -> (u64, u64) {
        let rows = rows(nodes);
        assert_eq!(rows.len(), 1);
        let row = rows.values().next().unwrap();
        (row.percentile(0.5), row.percentile(0.95))
    }

    /// One slow query on one node made the median of all nodes ten seconds.
    #[test]
    fn the_median_of_several_nodes_is_that_of_all_their_queries() {
        let quick = node(126, 24, 160, 200, &[(20, 60), (30, 59), (160, 7)]);
        let slow = node(1, 10_038, 10_038, 10_038, &[(10_000, 1)]);
        assert_eq!(middle_and_end(&[quick.clone(), slow.clone()]), (30, 160));
        let all = [quick, slow];
        let rows = rows(&all);
        let row = rows.values().next().unwrap();
        assert_eq!((row.count, row.errors), (127, 2));
        assert_eq!((row.early, row.early_empty), (4, 2));

        // Many slow ones do count.
        let slow = node(40, 10_000, 10_000, 10_000, &[(10_000, 40)]);
        assert_eq!(middle_and_end(&[all[0].clone(), slow]), (30, 10_000));
    }

    /// A node before `times` was sent has three numbers to go by.
    #[test]
    fn an_older_node_counts_by_its_percentiles() {
        let older = node(100, 24, 158, 9000, &[]);
        assert_eq!(middle_and_end(std::slice::from_ref(&older)), (24, 158));
        let one = node(1, 10_038, 10_038, 10_038, &[]);
        assert_eq!(middle_and_end(std::slice::from_ref(&one)), (10_038, 10_038));
        assert_eq!(middle_and_end(&[older, one]), (24, 158));
        assert_eq!(Row::default().percentile(0.5), 0);
    }

    #[test]
    fn answers_before_the_engine_was_ready_show_as_early_over_empty() {
        assert_eq!(early_before_ready(0, 0), "-");
        assert_eq!(early_before_ready(12, 9), "12/9");
        assert_eq!(early_before_ready(3, 0), "3/0");
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let cut: String = s.chars().take(n.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}
