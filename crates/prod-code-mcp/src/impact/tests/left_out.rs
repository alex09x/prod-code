/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Tests that reach a change in code that a `#[cfg]` leaves out on the node.

use crate::impact::analyze::analyze;
use crate::session::take_indexing_notes;
use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use serde_json::{Value, json};

const LIBRARY: &str = "pub fn opened() -> u32 {\n    1\n}\n";
const ONE: &str =
    "#[cfg(target_os = \"macos\")]\n#[test]\nfn on_mac() {\n    crate::opened();\n}\n";
const TESTS: &str = "#[cfg(target_os = \"macos\")]\n#[test]\nfn on_mac() {\n    crate::opened();\n}\n#[test]\nfn anywhere() {\n    crate::opened();\n}\n#[test]\nfn unlisted() {\n    crate::opened();\n}\n";

async fn tests_of_a_change(capabilities: Value) -> (Vec<String>, Vec<String>) {
    let (report, notes) = change(capabilities, TESTS).await;
    let names = report.tests.into_iter().map(|test| test.name);
    (names.collect(), notes)
}

async fn change(capabilities: Value, tests: &str) -> (crate::impact::ImpactReport, Vec<String>) {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("src/lib.rs", LIBRARY),
        ("src/checks.rs", tests),
    ]);
    ws.write("src/lib.rs", &LIBRARY.replace('1', "2"));
    let (library, checks) = (ws.path("src/lib.rs"), ws.path("src/checks.rs"));
    let has_others = tests.contains("anywhere");
    let gateway = ScriptedGateway::start(move |method, params| {
        let item = |name: &str, file: &std::path::Path, line: u64| {
            let start = json!({ "line": line, "character": 3 });
            let range = json!({ "start": start, "end": start });
            json!({ "name": name, "kind": 12, "uri": answers::uri(file), "range": range,
                "selectionRange": range })
        };
        match method {
            "prod-code/capabilities" => capabilities.clone(),
            "textDocument/documentSymbol" => {
                json!([answers::document_symbol("opened", 12, 1, 3, 8)])
            }
            "textDocument/prepareCallHierarchy" => json!([item("opened", &library, 0)]),
            "callHierarchy/incomingCalls" => {
                let call = |name: &str, line: u64| json!({ "from": item(name, &checks, line), "fromRanges": [] });
                match has_others {
                    true => json!([
                        call("on_mac", 2),
                        call("anywhere", 6),
                        call("unlisted", 10)
                    ]),
                    false => json!([call("on_mac", 2)]),
                }
            }
            "workspace/symbol" => {
                // Without this mark it waited for the index of the change, up to 10 s for each test.
                assert_eq!(params["prodCodeReading"], true, "{params}");
                match params["query"] == "anywhere" {
                    true => json!([answers::symbol("anywhere", 12, &checks, 7, 4)]),
                    false => json!([]),
                }
            }
            _ => json!([]),
        }
    })
    .await;
    let report = analyze(gateway.addr(), &ws.root(), None, 2).await.unwrap();
    let notes = take_indexing_notes(&ws.root()).into_iter();
    (report, notes.map(|note| note.text).collect())
}

/// "no test reaches the changed functions", and nothing was run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_change_that_only_tests_of_another_platform_reach_runs_the_whole_suite() {
    let (report, _) = change(answers::ridx_capabilities(), ONE).await;
    assert!(report.tests.is_empty());
    let reason = report.full_suite_reason().unwrap();
    assert!(
        reason.contains(
            "leaves every test that reaches the change out on this node: on_mac (src/checks.rs:3)"
        ),
        "{reason}"
    );
    assert!(
        !report.render().contains("none reach the changed"),
        "{}",
        report.render()
    );
}

/// Cargo runs no test of that name and ends well, so the change looked covered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_test_that_is_not_compiled_here_is_named_and_not_run() {
    // One that the index lacks for another reason is for Cargo to tell about.
    let (tests, notes) = tests_of_a_change(answers::ridx_capabilities()).await;
    assert_eq!(tests, ["anywhere", "unlisted"]);
    let note = notes.join("|");
    assert!(
        note.starts_with("Not run: on_mac (src/checks.rs:3). Such a test"),
        "{note}"
    );
    // Every caller that an older server lists is in compiled code, and a search of it can miss one.
    let (tests, notes) = tests_of_a_change(Value::Null).await;
    assert_eq!(tests, ["anywhere", "on_mac", "unlisted"]);
    assert_eq!(notes, Vec::<String>::new());
}
