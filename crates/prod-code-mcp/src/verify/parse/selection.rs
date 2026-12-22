/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Whether a filtered test run ran any test at all. Several runners exit 0 when the filter
//! matches nothing (`go test`, `cargo test`, Vitest, Jest, CTest), so their success alone says
//! nothing about the tests that were asked for (#2369).

use crate::verify::types::{
    CppBuild, Diagnostic, JsTestRunner, NO_TESTS_MATCHED, ProjectTools, PythonTestRunner,
};

/// A run whose filter was not blank, and what its parser counted.
pub(crate) struct FilteredRun<'a> {
    pub language: &'a str,
    pub tools: &'a ProjectTools,
    pub filter: &'a str,
    pub succeeded: bool,
    pub counted: u64,
    pub stdout: &'a str,
    pub stderr: &'a str,
}

impl FilteredRun<'_> {
    /// The error for a run in which the filter selected no test, when its output shows that. A
    /// skipped test was selected. A runner whose output is not understood gives no answer.
    pub(crate) fn no_match(&self) -> Option<Diagnostic> {
        if self.counted > 0 || !self.selected_nothing() {
            return None;
        }
        let what = match self.language {
            "rust" => "Rust",
            "go" => "Go",
            "python" => "Python",
            "typescript" => "JavaScript/TypeScript",
            "swift" => "Swift",
            "cpp" => "C/C++",
            other => other,
        };
        Some(Diagnostic {
            level: "error".to_string(),
            code: Some(NO_TESTS_MATCHED.to_string()),
            message: format!(
                "No {what} tests matched filter `{}` in the selected workspace; check the \
                 `workspace` argument when testing another Git worktree.",
                self.filter
            ),
            file: None,
            line: None,
            column: None,
        })
    }

    fn selected_nothing(&self) -> bool {
        let said = |text: &str| self.stdout.contains(text) || self.stderr.contains(text);
        match self.language {
            "rust" => self.succeeded && !self.stdout.lines().any(ignored_a_rust_test),
            "go" => self.succeeded && no_go_test_ran(self.stdout),
            "python" => match self.tools.python_tests {
                PythonTestRunner::Pytest => said(" deselected in ") || said("no tests ran"),
                PythonTestRunner::Unittest => said("Ran 0 tests"),
            },
            "typescript" => match self.tools.js_tests {
                // Both count the tests a name filter left out as skipped and exit 0.
                JsTestRunner::Vitest => {
                    said("No test files found") || self.succeeded && said("Tests ")
                }
                JsTestRunner::Jest => said("No tests found") || self.succeeded && said("Tests:"),
                JsTestRunner::BunTest => {
                    said(" matched 0 tests") || said("did not match any test files")
                }
                JsTestRunner::Mocha => {
                    self.succeeded && said("0 passing") && !said(" pending") && !said(" failing")
                }
                JsTestRunner::Script => false,
            },
            "swift" => {
                said("No matching test cases were run")
                    || self.succeeded && said("Executed 0 tests") && !said("Test run with ")
            }
            "cpp" => match self.tools.cpp {
                CppBuild::CMake => said("No tests were found!!!"),
                CppBuild::Meson => said("No suitable tests defined"),
                CppBuild::Make => false,
            },
            _ => false,
        }
    }
}

fn ignored_a_rust_test(line: &str) -> bool {
    line.starts_with("test result:")
        && line
            .split(';')
            .any(|part| part.ends_with(" ignored") && part.trim() != "0 ignored")
}

/// True when the output is that of `go test -json` and names no test. The plain text of a command
/// the project wrote itself is not counted either way.
fn no_go_test_ran(stdout: &str) -> bool {
    let mut events = 0;
    for line in stdout.lines() {
        let Ok(event) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if event.get("Test").is_some() {
            return false;
        }
        events += usize::from(event.get("Action").is_some());
    }
    events > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nothing(language: &str, tools: &ProjectTools, succeeded: bool, stdout: &str) -> bool {
        let run = FilteredRun {
            language,
            tools,
            filter: "absent",
            succeeded,
            counted: 0,
            stdout,
            stderr: "",
        };
        run.no_match().is_some()
    }

    #[test]
    fn a_go_filter_without_a_match_is_found_among_the_events() {
        let tools = ProjectTools::default();
        let none = "{\"Action\":\"start\",\"Package\":\"m\"}\n\
                    {\"Action\":\"output\",\"Package\":\"m\",\"Output\":\"testing: warning: no tests to run\\n\"}\n\
                    {\"Action\":\"pass\",\"Package\":\"m\"}\n";
        assert!(nothing("go", &tools, true, none));
        let skipped = "{\"Action\":\"skip\",\"Package\":\"m\",\"Test\":\"TestA\"}\n";
        assert!(!nothing("go", &tools, true, skipped));
        assert!(!nothing("go", &tools, true, "ok  \tm\t0.005s\n"));
        // What failed did so for its own reason.
        assert!(!nothing("go", &tools, false, none));
    }

    #[test]
    fn an_ignored_rust_test_was_selected() {
        let tools = ProjectTools::default();
        let result = |ignored: u32| {
            format!(
                "test result: ok. 0 passed; 0 failed; {ignored} ignored; 0 measured; 3 filtered out\n"
            )
        };
        assert!(nothing("rust", &tools, true, &result(0)));
        assert!(!nothing("rust", &tools, true, &(result(0) + &result(1))));
        assert!(!nothing("rust", &tools, false, ""), "it did not compile");
    }

    #[test]
    fn every_runner_says_it_in_its_own_words() {
        let mut tools = ProjectTools::default();
        assert!(nothing(
            "python",
            &tools,
            false,
            "\n1 deselected in 0.00s\n"
        ));
        assert!(!nothing(
            "python",
            &tools,
            false,
            "/usr/bin/python3: No module named pytest\n"
        ));
        assert!(!nothing("python", &tools, true, "1 skipped in 0.01s\n"));
        tools.python_tests = PythonTestRunner::Unittest;
        assert!(nothing("python", &tools, false, "Ran 0 tests in 0.000s\n"));
        tools.js_tests = JsTestRunner::BunTest;
        let bun = "error: regex \"absent\" matched 0 tests. Searched 1 file (skipping 2 tests)\n";
        assert!(nothing("typescript", &tools, false, bun));
        tools.js_tests = JsTestRunner::Vitest;
        assert!(nothing(
            "typescript",
            &tools,
            true,
            " Tests  3 skipped (3)\n"
        ));
        tools.js_tests = JsTestRunner::Script;
        assert!(!nothing("typescript", &tools, true, "done\n"));
        assert!(nothing("cpp", &tools, true, "No tests were found!!!\n"));
    }
}
