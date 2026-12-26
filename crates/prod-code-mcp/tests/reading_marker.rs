/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A tool that only shows an answer says so with its question, which then need not wait for the
//! index. A tool that writes edits from the answer must not say it.

use prod_code_mcp::tools::execute_tool;
use prod_code_protocol::readiness::{READING_ANY, READING_MEMBER, needs_index};
use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const LIB: &str = "pub trait Run {
    fn run(&self);
}
pub struct Cart;
impl Run for Cart {
    fn run(&self) {}
}
pub fn start(cart: &Cart, times: u8) {
    cart.run();
}
pub fn twice(cart: &Cart) {
    start(cart, 2);
}
pub mod total;
";

/// A method in another file than its type.
const TOTAL: &str = "impl crate::Cart {
    pub fn total(&self) -> u8 {
        0
    }
}
pub fn again(cart: &crate::Cart) {
    crate::start(cart, 1);
}
";

/// The questions to the index that `tool` asks, each with what it says about its reader.
/// Whether the tool is content with the answers does not matter.
async fn asked(tool: &str, args: Value) -> Vec<(String, Value)> {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"shop\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("src/lib.rs", LIB),
        ("src/total.rs", TOTAL),
    ]);
    let (lib, total) = (ws.path("src/lib.rs"), ws.path("src/total.rs"));
    // The last commit has another signature.
    std::fs::write(&lib, LIB.replace("times: u8", "times: u16")).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let recorded = seen.clone();
    let gateway = ScriptedGateway::start(move |method, params| {
        if needs_index(method) {
            let question = (method.to_string(), params[READING_MEMBER].clone());
            recorded.lock().unwrap().push(question);
        }
        let item = |line: u32, name: &str| {
            let mut item = answers::locations(&lib, &[(line, 8)])[0].take();
            item["name"] = name.into();
            item["kind"] = 12.into();
            item["selectionRange"] = item["range"].clone();
            item
        };
        let ends_with = |member: &Value, end: &str| member.as_str().unwrap_or("").ends_with(end);
        match method {
            "workspace/symbol" if ends_with(&params["query"], "total") => {
                json!([answers::symbol("total", 6, &total, 2, 12)])
            }
            "workspace/symbol" => json!([answers::symbol("start", 12, &lib, 8, 8)]),
            "textDocument/prepareCallHierarchy" => json!([item(8, "start")]),
            "callHierarchy/incomingCalls" => {
                json!([{ "from": item(11, "twice"), "fromRanges": [] }])
            }
            "callHierarchy/outgoingCalls" => json!([{ "to": item(11, "twice"), "fromRanges": [] }]),
            "textDocument/definition" => answers::locations(&lib, &[(8, 8)]),
            "textDocument/references" => answers::locations(&lib, &[(12, 5)]),
            "textDocument/implementation" => answers::locations(&lib, &[(5, 14)]),
            "textDocument/documentSymbol" if ends_with(&params["textDocument"]["uri"], "l.rs") => {
                let block = answers::document_symbol("impl Cart", 19, 1, 5, 6);
                let method = answers::document_symbol("total", 6, 2, 4, 12);
                json!([answers::nested(block, vec![method])])
            }
            "textDocument/documentSymbol" => {
                json!([answers::document_symbol("start", 12, 8, 10, 8)])
            }
            _ => Value::Null,
        }
    })
    .await;
    let _ = execute_tool(gateway.addr(), &ws.root(), tool, args).await;
    let seen = seen.lock().unwrap().clone();
    assert!(!seen.is_empty(), "{tool} asked nothing");
    seen
}

fn at(line: u32, character: u32) -> Value {
    json!({ "path": "src/lib.rs", "line": line, "character": character })
}

#[tokio::test]
async fn a_tool_that_only_reads_says_so() {
    let start = json!({ "symbol": "start" });
    for (tool, args) in [
        ("code_definition", at(12, 5)),
        ("code_references", at(8, 8)),
        ("code_references", start.clone()),
        ("code_symbols", json!({ "query": "start" })),
        ("code_symbols", json!({ "query": "Cart::start" })),
        ("code_definition", json!({ "symbol": "library::Thing" })),
        ("code_implementations", at(1, 11)),
        ("code_callers", start.clone()),
        ("code_callees", at(8, 8)),
        ("code_supertypes", at(4, 12)),
        ("code_slice", start),
        ("code_slice", json!({ "symbol": "Cart::total" })),
    ] {
        let seen = asked(tool, args).await;
        assert!(
            seen.iter().all(|(_, reading)| !reading.is_null()),
            "{tool}: {seen:?}"
        );
    }
}

/// Where a question has often no answer, or names are listed, nothing is no reason to wait.
#[tokio::test]
async fn a_question_that_often_finds_nothing_takes_that_for_an_answer() {
    let (exact, any) = (json!(true), json!(READING_ANY));
    let start = json!({ "symbol": "start" });
    let deep = json!({ "symbol": "start", "depth": 2 });
    for (tool, args, method, expected) in [
        ("code_definition", &start, "workspace/symbol", vec![&exact]),
        (
            "code_references",
            &start,
            "textDocument/references",
            vec![&exact],
        ),
        // Uses that the list of the server lacks are looked for in the sources.
        (
            "code_references",
            &start,
            "textDocument/definition",
            vec![&any],
        ),
        (
            "code_callers",
            &deep,
            "callHierarchy/incomingCalls",
            vec![&exact, &any],
        ),
        (
            "code_callees",
            &start,
            "callHierarchy/outgoingCalls",
            vec![&any],
        ),
        ("code_slice", &start, "textDocument/definition", vec![&any]),
        (
            "code_symbols",
            &json!({ "query": "start" }),
            "workspace/symbol",
            vec![&any],
        ),
    ] {
        let seen = asked(tool, args.clone()).await;
        let mut said: Vec<&Value> = seen
            .iter()
            .filter(|(asked, _)| asked == method)
            .map(|(_, reading)| reading)
            .collect();
        said.dedup();
        assert_eq!(said, expected, "{tool}: {seen:?}");
    }
}

#[tokio::test]
async fn a_tool_that_writes_does_not() {
    for (tool, change, value) in [
        ("code_change_signature", "params", json!(["times", "cart"])),
        ("code_rename", "new_name", json!("begin")),
    ] {
        let mut args = json!({ "symbol": "start", "apply": false });
        args[change] = value;
        let seen = asked(tool, args).await;
        assert!(
            seen[0].0 == "workspace/symbol" && seen.len() > 1,
            "{tool}: {seen:?}"
        );
        assert!(
            seen.iter().all(|(_, reading)| reading.is_null()),
            "{tool}: {seen:?}"
        );
    }
}

/// `code_impact` picks the tests to run. One that an early answer left out would not be run.
#[tokio::test]
async fn the_choice_of_tests_waits_for_the_index() {
    let seen = asked("code_impact", json!({})).await;
    assert!(
        seen.iter().all(|(_, reading)| reading.is_null()),
        "{seen:?}"
    );
}

/// The places that a plan finds go into its edits, and a new item of the name must not be left out.
#[tokio::test]
async fn a_plan_that_writes_waits_with_its_searches() {
    let list = json!({ "id": "all", "tool": "symbols", "args": { "query": "start" } });
    let one = json!({ "id": "one", "tool": "resolve", "args": { "symbol": "start" } });
    let edit = json!({ "path": "src/lib.rs", "old": "cart, 2", "new": "cart, 3" });
    let diff = json!({ "id": "diff", "tool": "preview", "args": { "edits": [edit] } });
    for (plan, expected) in [
        (
            json!({ "steps": [list, one] }),
            [json!(READING_ANY), json!(true)],
        ),
        (
            json!({ "steps": [list, one], "apply": true }),
            [Value::Null, Value::Null],
        ),
        (
            json!({ "steps": [list, one, diff] }),
            [Value::Null, Value::Null],
        ),
    ] {
        let seen = asked("code_workflow", plan).await;
        let said: Vec<&Value> = seen.iter().map(|(_, reading)| reading).collect();
        assert!(said.len() >= 2, "{seen:?}");
        assert_eq!([said[0], said[said.len() - 1]], expected.each_ref());
    }
}
