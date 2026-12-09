/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! An overlay type check that never answers must not hold a Rust signature preview: the planned
//! edits come back marked as not type-checked, and a write is refused.

use prod_code_mcp::tools::execute_tool;
use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use std::time::{Duration, Instant};

const PARAMS: &str = "p1: u32, p2: u32, p3: u32, p4: u32, p5: u32, p6: u32, p7: u32, \
                      p8: u32, p9: u32, p10: u32, p11: u32, p12: u32, p13: u32, p14: u32";
const ARGS: &str = "1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14";

fn position(text: &str, needle: &str) -> (u32, u32) {
    let at = text.find(needle).unwrap();
    let before = &text[..at];
    (
        before.bytes().filter(|b| *b == b'\n').count() as u32,
        before.rsplit('\n').next().unwrap().chars().count() as u32,
    )
}

/// Runs `code_change_signature` adding one parameter to a 14-parameter function with three
/// callers. Returns the rendered text, whether it is an error, and the library file as it was.
async fn run(stall: bool, apply: bool) -> (String, bool, String, String) {
    // Read when each step starts; every test of this binary sets the same values.
    unsafe {
        std::env::set_var("PROD_CODE_SIGNATURE_STRUCTURAL_BUDGET_MS", "300");
        std::env::set_var("PROD_CODE_SIGNATURE_VALIDATION_BUDGET_MS", "500");
    }
    let lib = format!(
        "pub fn wide({PARAMS}) -> u32 {{ p1 }}\n\
         pub fn first() -> u32 {{ wide({ARGS}) }}\n\
         pub fn second() -> u32 {{ wide({ARGS}) }}\n"
    );
    let other = format!("pub fn third() -> u32 {{ crate::wide({ARGS}) }}\n");
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname='demo'\nversion='0.1.0'\nedition='2021'\n",
        ),
        ("src/lib.rs", &lib),
        ("src/other.rs", &other),
    ]);
    ws.commit();
    let (lib_path, other_path) = (ws.path("src/lib.rs"), ws.path("src/other.rs"));
    let first = position(&lib, "{ wide(1");
    let first = (first.0, first.1 + 2);
    let second_line = lib.lines().position(|l| l.contains("fn second")).unwrap() as u32;
    let second_at = (second_line, first.1 + 1); // `second` is one letter longer than `first`
    let third = position(&other, "wide(1");
    let (decl_line, decl_col) = position(&lib, "wide(p1");
    let remote = ScriptedGateway::start(move |method, _| match method {
        "prodCode/structuralReplace" => serde_json::json!({ "prod-code/no-response": true }),
        "textDocument/references" => {
            let at = |path: &std::path::Path, (line, col): (u32, u32)| {
                serde_json::json!({
                    "uri": format!("file://{}", path.display()),
                    "range": {
                        "start": { "line": line, "character": col },
                        "end": { "line": line, "character": col + 4 }
                    }
                })
            };
            serde_json::json!([
                at(&lib_path, first),
                at(&lib_path, second_at),
                at(&other_path, third)
            ])
        }
        "textDocument/diagnostic" if stall => serde_json::json!({ "prod-code/no-response": true }),
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    })
    .await;

    let started = Instant::now();
    let outcome = tokio::time::timeout(
        Duration::from_secs(20),
        execute_tool(
            remote.addr(),
            &ws.root(),
            "code_change_signature",
            serde_json::json!({
                "path": "src/lib.rs",
                "line": decl_line + 1,
                "character": decl_col + 1,
                "params": [
                    "p1", "p2", "p3", "p4", "p5", "p6", "p7", "p8", "p9", "p10", "p11", "p12",
                    "p13", "p14",
                    "extra: Option<&mut Vec<Option<u32>>> = None"
                ],
                "apply": apply,
            }),
        ),
    )
    .await
    .expect("the call returns within the budget instead of hanging");
    assert!(started.elapsed() < Duration::from_secs(15));
    let (text, is_error) = match outcome {
        Ok(result) => (
            format!("{:?}", result.content).replace("\\n", "\n"),
            result.is_error,
        ),
        Err(err) => (format!("{err:#}"), true),
    };
    (
        text,
        is_error,
        ws.read("src/lib.rs"),
        ws.read("src/other.rs"),
    )
}

#[tokio::test]
async fn a_preview_whose_type_check_never_answers_is_returned_marked_unchecked() {
    let (text, is_error, lib, _) = run(true, false).await;
    assert!(!is_error, "{text}");
    assert!(
        text.contains("p14: u32, extra: Option<&mut Vec<Option<u32>>>)"),
        "{text}"
    );
    assert_eq!(text.matches("14, None)").count(), 3, "{text}");
    assert!(text.contains("NOT TYPE-CHECKED"), "{text}");
    assert!(!text.contains("passes validation"), "{text}");
    assert!(
        lib.contains("wide(1, 2") && !lib.contains("None"),
        "a preview writes nothing"
    );
}

#[tokio::test]
async fn an_apply_whose_type_check_never_answers_writes_nothing() {
    let (text, is_error, lib, other) = run(true, true).await;
    assert!(is_error, "{text}");
    assert!(text.contains("validation did not finish"), "{text}");
    assert!(
        !lib.contains("None") && !other.contains("None"),
        "nothing is written"
    );
}

#[tokio::test]
async fn a_preview_whose_type_check_finishes_has_no_unchecked_marker() {
    let (text, is_error, _, _) = run(false, false).await;
    assert!(!is_error, "{text}");
    assert!(
        text.contains("the proposal passes validation: 0 errors"),
        "{text}"
    );
    assert!(!text.contains("NOT TYPE-CHECKED"), "{text}");
}
