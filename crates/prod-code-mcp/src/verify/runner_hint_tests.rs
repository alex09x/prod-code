/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::path::Path;

use super::*;

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn a_workflow_line_needs_mitts_and_one_of_its_build_commands() {
    for line in [
        "      - run: mitts test --workspace",
        "        run: mitts check --bin xref",
        "      - run: mitts clippy --all-targets -- -D warnings",
        "mitts build --release",
        "        run: /opt/bin/mitts build",
        "      - run: mitts fmt --all --check # then mitts test",
    ] {
        assert_eq!(line_runs_mitts(line), !line.contains("# then"), "{line}");
    }
    for line in [
        "      - run: curl -fsSL https://mittsbuild.com/install.sh | sh",
        "      - run: mitts --version",
        "      - run: mitts fmt --all --check",
        "      - uses: ./.github/actions/install-mitts",
        "      - run: mitts-cache test",
        "      - run: cargo test --workspace",
        "      # - run: mitts test --workspace",
        "#   run: mitts clippy",
        "      - run: mitts",
        "      - run: mitts testing",
    ] {
        assert!(!line_runs_mitts(line), "{line}");
    }
}

#[test]
fn a_workflow_is_a_yml_or_yaml_file_directly_in_the_workflow_directory() {
    let ci = "steps:\n  - run: mitts test --workspace\n";
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(mitts_requirement(dir.path()), None);
    write(&dir.path().join(".github/workflows/notes.md"), ci);
    write(&dir.path().join(".github/workflows/sub/ci.yml"), ci);
    write(&dir.path().join(".github/ci.yml"), ci);
    assert_eq!(mitts_requirement(dir.path()), None);
    write(&dir.path().join(".github/workflows/b.yaml"), ci);
    assert_eq!(
        mitts_requirement(dir.path()).as_deref(),
        Some(".github/workflows/b.yaml runs Mitts")
    );
    write(&dir.path().join(".github/workflows/a.yml"), ci);
    assert_eq!(
        mitts_requirement(dir.path()).as_deref(),
        Some(".github/workflows/a.yml runs Mitts"),
        "the first name in order is the one named"
    );
}

#[test]
fn a_file_that_is_too_large_or_unreadable_is_skipped_without_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let mut big = "x\n".repeat(MAX_BYTES as usize / 2 + 1);
    big.push_str("- run: mitts test\n");
    write(&dir.path().join(".github/workflows/ci.yml"), &big);
    write(
        &dir.path().join("AGENTS.md"),
        &format!("{big}Use Mitts for all builds.\n"),
    );
    // Not UTF-8, and a directory with the name of an instruction file.
    std::fs::write(
        dir.path().join(".github/workflows/bin.yml"),
        [0xff, 0xfe, 0x00],
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("CLAUDE.md")).unwrap();
    assert_eq!(mitts_requirement(dir.path()), None);
}

fn says(text: &str) -> bool {
    requires_mitts(text)
}

#[test]
fn an_instruction_that_requires_mitts_for_builds_or_tests() {
    for text in [
        "All Rust builds and tests must use\nMitts.",
        "No Cargo, use Mitts for all builds.",
        "Build and test with **Mitts**.",
        "# Rules\n\n- Use `mitts test` for tests.\n",
        "Use Mitts for Rust builds, formatting, tests, and linting.",
        "1. Rust builds go through Mitts.",
        "Do not use Cargo directly; run tests with Mitts.",
        "Mitts is required for every build.",
        "> Never run Cargo. Use Mitts for builds.",
    ] {
        assert!(says(text), "{text}");
    }
}

#[test]
fn an_instruction_that_does_not_require_mitts() {
    for text in [
        "Never use Mitts; use Cargo for all builds.",
        "Do not use mitts here. Builds and tests run with Cargo.",
        "Don\u{2019}t use Mitts for builds.",
        "Avoid Mitts for tests.",
        "We use Cargo for builds and tests.",
        "Mitts is a build tool.",
        "Use Mitts\n\nfor all builds.",
        "Tests run in CI.\n- Mitts\n- builds",
        "```\nmitts test\n```\nBuilds run in CI.",
        "Use mitts.toml for tests.",
        "# Build with Mitts\n",
        "Mitts is not required for builds.",
        "Mitts isn\u{2019}t needed for tests.",
        "Mitts must not be used for builds.",
        "Mitts is optional for builds and tests.",
        "All Rust builds and tests run with Cargo; Mitts is not required.",
    ] {
        assert!(!says(text), "{text}");
    }
}

#[test]
fn a_negation_that_is_not_aimed_at_mitts_does_not_hide_a_requirement() {
    assert!(says("Use Mitts and not Cargo for all builds."));
    assert!(says("Mitts is required for builds, not optional."));
}

#[test]
fn a_negation_aimed_at_cargo_does_not_hide_a_requirement() {
    assert!(says("No Cargo, use Mitts for all builds."));
    assert!(says("Never use Cargo. Use Mitts for all tests."));
    assert!(says("Do not use Cargo; use Mitts for builds."));
    assert!(says("Do not run tests without Mitts."));
}

#[test]
fn the_instruction_files_are_read_in_order_at_the_root_only() {
    let dir = tempfile::tempdir().unwrap();
    write(
        &dir.path().join("docs/AGENTS.md"),
        "Use Mitts for all builds.",
    );
    assert_eq!(mitts_requirement(dir.path()), None);
    write(&dir.path().join("CLAUDE.md"), "Use Mitts for all builds.");
    assert_eq!(
        mitts_requirement(dir.path()).as_deref(),
        Some("CLAUDE.md requires Mitts")
    );
    write(&dir.path().join("AGENTS.md"), "Build with Mitts.");
    assert_eq!(
        mitts_requirement(dir.path()).as_deref(),
        Some("AGENTS.md requires Mitts")
    );
}

#[test]
fn the_refusal_names_the_source_the_keys_the_file_and_code_exec() {
    let text = refusal("AGENTS.md requires Mitts");
    for needle in [
        "AGENTS.md requires Mitts",
        "[rust] runner = \"mitts\"",
        "[rust] runner = \"cargo\"",
        "prod-code.toml",
        "code_exec",
    ] {
        assert!(text.contains(needle), "{needle}: {text}");
    }
}
