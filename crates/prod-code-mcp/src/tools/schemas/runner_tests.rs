/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The tool descriptions name Mitts as the default Rust runner and Cargo as the opt-in
//! (`[rust] runner = "cargo"`), never a fixed `cargo check` / `cargo test`.

use super::{COMPILE_DESCRIPTION, build_tools_raw};

const OPT_IN: &str = "[rust] runner = \"cargo\"";

fn description(name: &str) -> String {
    build_tools_raw()
        .into_iter()
        .find(|t| t.name == name)
        .unwrap_or_else(|| panic!("no tool {name}"))
        .description
}

#[test]
fn execution_tools_name_mitts_as_default_and_cargo_as_opt_in() {
    for (tool, mitts) in [
        ("code_check", "`mitts check` by default"),
        ("code_lint", "`mitts clippy` by default"),
        ("code_test", "`mitts test` by default"),
        ("code_benchmarks", "`mitts bench` by default"),
    ] {
        let text = description(tool);
        assert!(text.contains(mitts), "{tool}: {text}");
        assert!(text.contains(OPT_IN), "{tool}: {text}");
    }
}

#[test]
fn coverage_is_refused_under_mitts_with_the_cargo_hint() {
    let coverage = description("code_coverage");
    assert!(coverage.contains(OPT_IN), "{coverage}");
    assert!(coverage.contains("refused"), "{coverage}");
    assert!(coverage.contains("--no-report --lib"), "{coverage}");
    for stale in ["mitts llvm-cov", "--summary-only", "Mitts has no coverage"] {
        assert!(!coverage.contains(stale), "{coverage}");
    }
    let args = build_tools_raw()
        .into_iter()
        .find(|t| t.name == "code_coverage")
        .expect("code_coverage is advertised")
        .input_schema["properties"]["args"]["description"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(!args.contains("mitts llvm-cov"), "{args}");
    assert!(args.contains("--no-report --lib"), "{args}");
}

#[test]
fn fix_plans_no_cargo_fix() {
    for tool in ["code_check", "code_lint"] {
        let text = description(tool);
        assert!(text.contains("plans no `cargo fix`"), "{tool}: {text}");
    }
}

#[test]
fn compile_descriptions_name_mitts_check_and_the_cargo_opt_in() {
    assert!(COMPILE_DESCRIPTION.contains("`mitts check` by"));
    assert!(COMPILE_DESCRIPTION.contains(OPT_IN));
    for tool in build_tools_raw() {
        let verify = tool.input_schema["properties"]["verify"]["description"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        for text in [&tool.description, &verify] {
            if text.contains("cargo check") {
                assert!(
                    text.contains("mitts check") && text.contains(OPT_IN),
                    "{}: {text}",
                    tool.name
                );
            }
        }
    }
}
