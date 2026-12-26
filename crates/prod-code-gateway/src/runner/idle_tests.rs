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
const KIB: u64 = 1024;
const NOTHING: Work = work(0, 0);

const fn work(cpu_ms: u64, io_bytes: u64) -> Work {
    Work { cpu_ms, io_bytes }
}

/// When a command that does this between two looks is idle, looked at every five seconds for
/// five minutes.
fn idle_after(done: Work) -> Option<u64> {
    let start = Instant::now();
    let mut progress = Progress::new(LIMIT, start);
    (1..=60)
        .map(|look| look * 5)
        .find(|&seconds| progress.idle(start + Duration::from_secs(seconds), 0, done))
}

#[test]
fn output_cpu_time_and_io_each_put_the_limit_off() {
    let start = Instant::now();
    let at = |seconds: u64| start + Duration::from_secs(seconds);
    let (cpu_ms, io_bytes) = (1800, 60 * 32 * KIB);
    for (output, done) in [(1, NOTHING), (0, work(cpu_ms, 0)), (0, work(0, io_bytes))] {
        let mut progress = Progress::new(LIMIT, start);
        assert!(!progress.idle(at(59), output, done));
        assert!(!progress.idle(at(118), output, NOTHING), "{done:?}");
        assert!(progress.idle(at(119), output, NOTHING), "{done:?}");
    }
    let mut progress = Progress::new(LIMIT, start);
    assert!(progress.idle(at(60), 0, work(cpu_ms - 1, io_bytes - 1)));
}

/// What the loops took in five seconds on Linux nodes, and the log line on macOS.
#[test]
fn a_loop_that_waits_for_something_is_idle() {
    let curl_every_second = work(35, 0);
    let file_test_five_times_a_second = work(40, 0);
    let log_line_every_second = work(10, 100 * KIB);
    let curl_on_zfs = work(25, 5 * 51 * KIB / 8);
    for waits in [
        curl_every_second,
        curl_on_zfs,
        file_test_five_times_a_second,
        log_line_every_second,
    ] {
        assert_eq!(idle_after(waits), Some(60), "{waits:?}");
    }
}

#[test]
fn slow_work_adds_up_to_progress() {
    let throttled_compiler = work(200, 0);
    let slow_download = work(0, 5 * 40 * KIB);
    for works in [throttled_compiler, slow_download] {
        assert_eq!(idle_after(works), None, "{works:?}");
    }
}
