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
const NOTHING: Work = Work {
    cpu_ms: 0,
    disk_bytes: 0,
    call_bytes: 0,
};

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
    let mut cpu = NOTHING;
    cpu.cpu_ms = 1800;
    let mut disk = NOTHING;
    disk.disk_bytes = 60 * 64 * KIB;
    let mut calls = NOTHING;
    calls.call_bytes = 60 * 256 * KIB;
    for (output, done) in [(1, NOTHING), (0, cpu), (0, disk), (0, calls)] {
        let mut progress = Progress::new(LIMIT, start);
        assert!(!progress.idle(at(59), output, done));
        assert!(!progress.idle(at(118), output, NOTHING), "{done:?}");
        assert!(progress.idle(at(119), output, NOTHING), "{done:?}");
    }
    let too_little = Work {
        cpu_ms: cpu.cpu_ms - 1,
        disk_bytes: disk.disk_bytes - 1,
        call_bytes: calls.call_bytes - 1,
    };
    let mut progress = Progress::new(LIMIT, start);
    assert!(progress.idle(at(60), 0, too_little));
}

/// What the loops took in five seconds: the first two on an arm64 Linux node, the last on macOS.
#[test]
fn a_loop_that_waits_for_something_is_idle() {
    let curl_every_second = Work {
        cpu_ms: 35,
        disk_bytes: 0,
        call_bytes: 230 * KIB,
    };
    let file_test_five_times_a_second = Work {
        cpu_ms: 40,
        disk_bytes: 0,
        call_bytes: 125 * KIB,
    };
    let log_line_every_second = Work {
        cpu_ms: 10,
        disk_bytes: 100 * KIB,
        call_bytes: 35 * KIB,
    };
    for waits in [
        curl_every_second,
        file_test_five_times_a_second,
        log_line_every_second,
    ] {
        assert_eq!(idle_after(waits), Some(60), "{waits:?}");
    }
}

#[test]
fn slow_work_adds_up_to_progress() {
    let mut throttled_compiler = NOTHING;
    throttled_compiler.cpu_ms = 200;
    let mut slow_download = NOTHING;
    slow_download.disk_bytes = 5 * 100 * KIB;
    let mut slow_pipe = NOTHING;
    slow_pipe.call_bytes = 5 * 400 * KIB;
    for works in [throttled_compiler, slow_download, slow_pipe] {
        assert_eq!(idle_after(works), None, "{works:?}");
    }
}
