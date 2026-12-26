/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! How many tests a Rust test command ran, read from its output as it comes.

/// Counts the lines `running 3 tests` that every Rust test program begins with.
#[derive(Default)]
pub struct RustTestCount {
    line: Vec<u8>,
    programs: usize,
    tests: u64,
}

/// No line that is counted is longer than this.
const LINE: usize = 64;

impl RustTestCount {
    pub fn take(&mut self, output: &[u8]) {
        for &byte in output {
            if byte != b'\n' {
                if self.line.len() <= LINE {
                    self.line.push(byte);
                }
                continue;
            }
            let line = std::mem::take(&mut self.line);
            let Ok(line) = std::str::from_utf8(&line) else {
                continue;
            };
            let count = line.trim_end().strip_prefix("running ").and_then(|rest| {
                let count = rest.strip_suffix(" tests").or(rest.strip_suffix(" test"))?;
                count.parse::<u64>().ok()
            });
            if let Some(count) = count {
                self.programs += 1;
                self.tests += count;
            }
        }
    }

    /// Whether test programs ran and none of them had a test to run. Cargo calls that a success.
    pub fn ran_nothing(&self) -> bool {
        self.programs > 0 && self.tests == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tests_of_all_programs_count_wherever_the_output_is_cut() {
        let ran_nothing = |parts: &[&str]| {
            let mut count = RustTestCount::default();
            parts.iter().for_each(|part| count.take(part.as_bytes()));
            count.ran_nothing()
        };
        let empty = "\nrunning 0 tests\n\ntest result: ok. 0 passed; 5 filtered out\n";
        assert!(ran_nothing(&[empty, empty]));
        assert!(ran_nothing(&["runn", "ing 0 te", "sts\r\n"]));
        assert!(!ran_nothing(&[empty, "running 1 test\ntest a ... ok\n"]));
        assert!(!ran_nothing(&[empty, "running 12", " tests\n"]));
        // Nothing that is known was printed.
        for other in [
            "",
            "Finished\n",
            "running 0 benchmarks\n",
            "running 0 tests",
        ] {
            assert!(!ran_nothing(&[other]), "{other}");
        }
        assert!(ran_nothing(&[&"x".repeat(500), "\n", empty]));
    }
}
