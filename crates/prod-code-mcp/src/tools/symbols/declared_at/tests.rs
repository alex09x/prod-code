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
use tempfile::tempdir;

#[test]
fn long_generated_line_stays_inside_the_fallback_budget() {
    let mut line = "call(x); ".repeat(12_000);
    line.push_str("fn needle() {}");
    let start = std::time::Instant::now();
    let declarations = declared_identifiers_on_line(&line);
    assert_eq!(declarations, [("needle".to_owned(), 108_003)]);
    assert!(
        start.elapsed() < SCAN_TIME,
        "scan took {:?}",
        start.elapsed()
    );
}

#[test]
fn cargo_target_root_detection_recognizes_integration_tests_and_rejects_unlinked_modules() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("tests")).unwrap();
    let lib = root.join("src/lib.rs");
    let unlinked = root.join("src/orphan.rs");
    let int_test = root.join("tests/lsp_reconnect.rs");
    std::fs::write(&lib, "").unwrap();
    std::fs::write(&unlinked, "").unwrap();
    std::fs::write(&int_test, "").unwrap();

    assert!(is_cargo_target_root(&lib));
    assert!(is_cargo_target_root(&int_test));
    assert!(!is_cargo_target_root(&unlinked));
}

#[test]
fn scan_timeout_fallback_declarations_matches_rust_prefix_and_exact_symbols() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("src/lib.rs"),
        "pub fn reserve_for_worktree() {}\npub(crate) fn reserve_memory() {}\nfn unrelated() {}\n",
    )
    .unwrap();

    let hits = scan_timeout_fallback_declarations(root, "reserve_", None, 10).unwrap();
    let names: Vec<&str> = hits.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(names, vec!["reserve_for_worktree", "reserve_memory"]);
}

/// Variables and fields of the name were listed in the order of the files, and the function
/// behind them was cut off.
#[test]
fn a_function_comes_before_the_variables_of_its_name() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();
    let locals = "fn a() {\n    let platform = 1;\n}\nstruct S {\n    platform: u8,\n}\n";
    std::fs::write(root.join("src/a.rs"), locals.repeat(9)).unwrap();
    let last = "fn platform_of() {}\npub fn platform() {}\n";
    std::fs::write(root.join("src/z.rs"), last).unwrap();
    for limit in [1, 3, 30] {
        let hits = scan_timeout_fallback_declarations(root, "platform", None, limit).unwrap();
        assert_eq!(hits.len(), limit.min(20), "{hits:?}");
        let first = (hits[0].name.as_str(), hits[0].line, hits[0].col);
        assert_eq!(first, ("platform", 2, 8));
        assert!(limit < 2 || hits[1].name == "platform_of", "{hits:?}");
    }
    for (line, name) in [
        ("pub(crate) fn run() {}", "run"),
        ("func (s *Server) Run() error {", "Run"),
        ("class Run:", "Run"),
    ] {
        assert!(names_item(line, line.find(name).unwrap()), "{line}");
    }
    for line in [
        "let run = 1;",
        "    run: u8,",
        "let mut run = 1;",
        "var run = 1",
    ] {
        assert!(!names_item(line, line.find("run").unwrap()), "{line}");
    }
}

#[test]
fn timeout_fallback_ignores_comments_and_string_literals() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("src/lib.rs"),
        "// fn compile_check_comment() {}\nconst FIXTURE: &str = r#\"\npub mod compile_check_string;\n\"#;\n/* 💡 */ pub mod compile_check_real;\n",
    )
    .unwrap();

    let hits = scan_timeout_fallback_declarations(root, "compile_check", None, 10).unwrap();
    let names: Vec<&str> = hits.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(names, vec!["compile_check_real"]);
    assert_eq!((hits[0].line, hits[0].col), (5, 17));
}

#[test]
fn a_deadline_inside_a_line_never_returns_partial_matches() {
    let line = "fn ok() {} ".repeat(200);
    assert!(identifiers(&line, Some(std::time::Instant::now())).is_none());
}

#[test]
fn repeated_names_keep_the_first_declaration_and_character_column() {
    let text = "π(); fn café() {} fn café() {}";
    let found = declared_identifiers_on_line(text);
    assert_eq!(found, [("café".into(), 8)]);
    assert_eq!(declared_at(text, "café"), Some(8));
}
