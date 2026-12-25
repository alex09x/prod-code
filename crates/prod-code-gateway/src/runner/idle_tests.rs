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

const LIMIT: Duration = Duration::from_secs(60);

fn work(cpu_ms: u64, io_bytes: u64) -> Work {
    Work { cpu_ms, io_bytes }
}

#[test]
fn output_cpu_time_and_io_each_put_the_limit_off() {
    let start = Instant::now();
    let at = |seconds: u64| start + Duration::from_secs(seconds);
    let nothing = Work::default();
    for (output, done) in [
        (1, nothing),
        (0, work(600, 0)),
        (0, work(0, PROGRESS_IO_BYTES)),
    ] {
        let mut progress = Progress::new(LIMIT, start);
        assert!(!progress.idle(at(59), output, done));
        assert!(!progress.idle(at(118), output, nothing), "{done:?}");
        assert!(progress.idle(at(119), output, nothing), "{done:?}");
    }
}

#[test]
fn a_process_that_only_wakes_up_now_and_then_is_idle() {
    let start = Instant::now();
    let mut progress = Progress::new(LIMIT, start);
    let looks = (1..=12).map(|look| start + Duration::from_secs(look * 5));
    let ended: Vec<bool> = looks
        .map(|now| progress.idle(now, 0, work(20, 4096)))
        .collect();
    assert_eq!(ended.iter().filter(|idle| **idle).count(), 1);
    assert_eq!(ended.last(), Some(&true));
}

#[test]
fn slow_work_adds_up_to_progress() {
    let start = Instant::now();
    let mut progress = Progress::new(LIMIT, start);
    for look in 1..=60 {
        let now = start + Duration::from_secs(look * 5);
        assert!(!progress.idle(now, 0, work(100, 0)), "{look}");
    }
}
