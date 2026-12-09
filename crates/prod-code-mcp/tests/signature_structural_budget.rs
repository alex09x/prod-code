/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A structural call-site rewrite that never answers must not hold a signature preview: the
//! calls are rewritten from the analyzer's references and the result says so.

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

#[tokio::test]
async fn a_structural_rewrite_that_never_answers_falls_back_to_the_references() {
    // Read when the rewrite starts; the only test in this binary, so nothing else sees it.
    unsafe { std::env::set_var("PROD_CODE_SIGNATURE_STRUCTURAL_BUDGET_MS", "300") };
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
    let (answer_lib, answer_other) = (lib_path.clone(), other_path.clone());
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
                at(&answer_lib, first),
                at(&answer_lib, second_at),
                at(&answer_other, third)
            ])
        }
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    })
    .await;

    let started = Instant::now();
    let result = tokio::time::timeout(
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
            }),
        ),
    )
    .await
    .expect("the preview returns within the budget instead of hanging")
    .expect("the change runs");
    assert!(started.elapsed() < Duration::from_secs(15));
    assert!(!result.is_error, "{result:?}");
    let text = format!("{:?}", result.content).replace("\\n", "\n");
    assert!(
        text.contains("p14: u32, extra: Option<&mut Vec<Option<u32>>>)"),
        "{text}"
    );
    assert_eq!(text.matches("14, None)").count(), 3, "{text}");
    assert!(
        text.contains("rewritten from the analyzer's references"),
        "{text}"
    );
    assert_eq!(ws.read("src/lib.rs"), lib, "a preview writes nothing");
}
