/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The default Rust lint reports clippy warnings without failing the run, as the hosted CI
//! lint step does; errors still fail it.

use crate::verify::parse::*;
use crate::verify::plan::*;
use crate::verify::types::*;

const WARNING: &str = r#"{"reason":"compiler-message","message":{"level":"warning","code":{"code":"clippy::needless_return"},"message":"unneeded `return` statement","spans":[{"file_name":"src/lib.rs","line_start":7,"column_start":5,"is_primary":true}]}}"#;
const ERROR: &str = r#"{"reason":"compiler-message","message":{"level":"error","code":{"code":"E0425"},"message":"cannot find value `x` in this scope","spans":[{"file_name":"src/main.rs","line_start":3,"column_start":9,"is_primary":true}]}}"#;

fn lint_report(stdout: &str, exit_code: i32) -> VerifyReport {
    let command = plan_command_basic("rust", VerifyKind::Lint, None).unwrap();
    let (diagnostics, fixes, benches, tests_passed, tests_failed, failures) =
        parse_verification_output(
            "rust",
            VerifyKind::Lint,
            stdout,
            "",
            &ProjectTools::default(),
        );
    VerifyReport {
        kind: VerifyKind::Lint,
        language: "rust".into(),
        command,
        exit_code: Some(exit_code),
        timed_out: false,
        duration_ms: 1000,
        diagnostics,
        tests_passed,
        tests_failed,
        failures,
        tail: String::new(),
        fixes,
        benches,
        usage: None,
        platform: None,
        executor: None,
    }
}

#[test]
fn the_rust_lint_plan_does_not_deny_warnings() {
    let command = plan_command_basic("rust", VerifyKind::Lint, None).unwrap();
    assert_eq!(
        command,
        [
            "cargo",
            "clippy",
            "--workspace",
            "--all-targets",
            "--message-format=json"
        ]
    );
    assert!(!command.iter().any(|a| a == "-D" || a == "warnings"));
}

#[test]
fn a_lint_run_with_only_warnings_passes_and_lists_them() {
    let report = lint_report(&format!("{WARNING}\n"), 0);
    assert!(report.ok());
    assert_eq!((report.errors(), report.warnings()), (0, 1));
    let text = report.render(10);
    assert!(text.contains("rust lint: OK"), "{text}");
    assert!(text.contains("src/lib.rs:7:5"), "{text}");
}

#[test]
fn a_lint_run_with_an_error_still_fails() {
    let report = lint_report(&format!("{WARNING}\n{ERROR}\n"), 101);
    assert!(!report.ok());
    assert_eq!((report.errors(), report.warnings()), (1, 1));
    let text = report.render(10);
    assert!(text.contains("FAILED (exit 101)"), "{text}");
    assert!(text.contains("src/main.rs:3:9"), "{text}");
}
