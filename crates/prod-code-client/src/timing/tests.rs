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

#[test]
fn slow_lookup_reports_and_stops_when_the_guard_drops() {
    use std::sync::mpsc::{RecvTimeoutError, channel};
    let (tx, rx) = channel();
    let first = Duration::from_millis(5);
    let stop = report_until_done(first, move |elapsed| tx.send(elapsed).unwrap());
    assert!(rx.recv_timeout(Duration::from_secs(3)).unwrap() >= first);
    drop(stop);
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(3)),
        Err(RecvTimeoutError::Disconnected)
    );
}

#[test]
fn quick_lookup_does_not_report() {
    use std::sync::mpsc::{RecvTimeoutError, channel};
    let (tx, rx) = channel();
    drop(report_until_done(Duration::from_secs(10), move |_| {
        tx.send(()).unwrap()
    }));
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(3)),
        Err(RecvTimeoutError::Disconnected)
    );
}
#[test]
fn disabled_timing_does_not_record_phases() {
    let now = std::time::Instant::now();
    let mut timing = QueryTiming {
        enabled: false,
        label: "unit",
        start: now,
        last: now,
        phases: vec![],
    };
    timing.mark("ignored");
    timing.report();
    assert_eq!(timing.phases, vec![]);
    assert_eq!(timing.last, now);
}
#[test]
fn enabled_timing_records_order_and_advances_boundary() {
    let now = std::time::Instant::now();
    let mut timing = QueryTiming {
        enabled: true,
        label: "unit",
        start: now,
        last: now,
        phases: vec![],
    };
    timing.mark("connect");
    let first = timing.last;
    timing.mark("response");
    assert_eq!(
        timing
            .phases
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>(),
        ["connect", "response"]
    );
    assert_eq!(timing.phases[0].1, (first - now).as_secs_f64() * 1000.0);
    assert_eq!(
        timing.phases[1].1,
        (timing.last - first).as_secs_f64() * 1000.0
    );
    timing.report();
    assert_eq!(timing.label, "unit");
}
