/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What an index did not have yet stands under the answer that it is about.

use prod_code_mcp::protocol::McpContentItem;
use prod_code_mcp::tools::execute_tool;
use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const NOTE: &str = "src/c.rs changed and is not in the index yet";

fn early(params: &Value, method: &str) -> Value {
    if params["method"] == method {
        json!({ "title": "rebuilding its index", "for_ms": 3000, "early": NOTE })
    } else {
        Value::Null
    }
}

async fn text_of(gateway: SocketAddr, root: &Path, tool: &str, args: Value) -> String {
    let result = execute_tool(gateway, root, tool, args).await.unwrap();
    let text = |item: McpContentItem| {
        let McpContentItem::Text { text } = item;
        text
    };
    let parts: Vec<String> = result.content.into_iter().map(text).collect();
    parts.join("\n")
}

fn crate_with(files: &[(&str, &str)]) -> Workspace {
    let manifest = "[package]\nname = \"shop\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    let mut all = vec![("Cargo.toml", manifest)];
    all.extend(files);
    Workspace::new(&all)
}

/// A call that ends sooner took the notes of every call in the checkout, and what the slower one
/// did not know read as final.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_note_stays_with_its_call_while_another_one_runs() {
    let ws = crate_with(&[("src/lib.rs", "pub fn start() {}\npub fn next() {}\n")]);
    let lib = ws.path("src/lib.rs");
    let entered = Arc::new(tokio::sync::Notify::new());
    let released = Arc::new(AtomicBool::new(false));
    let (is_entered, is_released) = (entered.clone(), released.clone());
    let gateway = ScriptedGateway::start(move |method, params| {
        let item = |line: u32, name: &str| {
            let mut item = answers::symbol(name, 12, &lib, line, 8);
            item["uri"] = item["location"]["uri"].clone();
            item["selectionRange"] = item["location"]["range"].clone();
            item["range"] = item["selectionRange"].clone();
            item
        };
        match method {
            "textDocument/prepareCallHierarchy" => json!([item(1, "start")]),
            "callHierarchy/outgoingCalls" if params["item"]["name"] == "start" => {
                json!([{ "to": item(2, "next"), "fromRanges": [] }])
            }
            // The first level has its note by now.
            "callHierarchy/outgoingCalls" => {
                is_entered.notify_one();
                while !is_released.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                json!([])
            }
            "prod-code/busy" => early(params, "callHierarchy/outgoingCalls"),
            _ => Value::Null,
        }
    })
    .await;
    let (node, root) = (gateway.addr(), ws.root());
    let slow = tokio::spawn({
        let root = root.clone();
        async move {
            let args = json!({ "path": "src/lib.rs", "line": 1, "character": 8, "depth": 2 });
            text_of(node, &root, "code_callees", args).await
        }
    });
    entered.notified().await;
    let other = json!({ "path": "src/lib.rs", "line": 1, "target_type": "u8" });
    let other = execute_tool(node, &root, "code_propose_expression", other).await;
    released.store(true, Ordering::SeqCst);
    assert!(!format!("{other:?}").contains(NOTE), "{other:?}");
    let slow = slow.await.unwrap();
    assert!(slow.contains("next") && slow.contains(NOTE), "{slow}");
}

/// The steps of a workflow look names up themselves.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_note_stays_with_its_workflow_while_another_one_runs() {
    let ws = crate_with(&[(
        "src/lib.rs",
        "pub struct Cart;\nimpl Cart {\n    fn run() {}\n}\n",
    )]);
    let lib = ws.path("src/lib.rs");
    let entered = Arc::new(tokio::sync::Notify::new());
    let released = Arc::new(AtomicBool::new(false));
    let (is_entered, is_released) = (entered.clone(), released.clone());
    let gateway = ScriptedGateway::start(move |method, params| match method {
        "workspace/symbol" if params["query"] == "Cart" => {
            json!([answers::symbol("Cart", 23, &lib, 1, 12)])
        }
        "textDocument/documentSymbol" => {
            is_entered.notify_one();
            while !is_released.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            let method = answers::document_symbol("run", 6, 3, 3, 8);
            let block = answers::document_symbol("impl Cart", 19, 2, 4, 6);
            json!([answers::nested(block, vec![method])])
        }
        "prod-code/busy" => early(params, "workspace/symbol"),
        _ => json!([]),
    })
    .await;
    let (node, root) = (gateway.addr(), ws.root());
    let plan = |step: Value| json!({ "steps": [step] });
    for tool in ["resolve", "read"] {
        released.store(false, Ordering::SeqCst);
        let slow = tokio::spawn({
            let step = json!({ "id": "one", "tool": tool, "args": { "symbol": "Cart::run" } });
            let (root, plan) = (root.clone(), plan(step));
            async move { text_of(node, &root, "code_workflow", plan).await }
        });
        entered.notified().await;
        let read = json!({ "id": "text", "tool": "read", "args": { "path": "src/lib.rs" } });
        let other = text_of(node, &root, "code_workflow", plan(read)).await;
        released.store(true, Ordering::SeqCst);
        assert!(!other.contains(NOTE), "{other}");
        let slow = slow.await.unwrap();
        assert!(slow.contains(NOTE), "{slow}");
    }
}

/// A file of another checkout, a clone beside this one say, is asked about there.
#[tokio::test]
async fn an_answer_about_another_checkout_has_its_note() {
    let here = crate_with(&[("src/lib.rs", "pub fn here() {}\n")]);
    let there = crate_with(&[(
        "src/lib.rs",
        "pub fn start() {}\npub fn next() { start() }\n",
    )]);
    let file = there.path("src/lib.rs");
    let places = answers::locations(&file, &[(2, 17)]);
    let gateway = ScriptedGateway::start(move |method, params| match method {
        "textDocument/references" => places.clone(),
        "prod-code/busy" => early(params, "textDocument/references"),
        _ => Value::Null,
    })
    .await;
    let args = json!({ "path": file, "line": 1, "character": 8 });
    let text = text_of(gateway.addr(), &here.root(), "code_references", args).await;
    assert!(
        text.contains("Found 1 reference") && text.contains(NOTE),
        "{text}"
    );
}

/// The name can be that of an item which a macro makes of the last change.
#[tokio::test]
async fn that_a_name_is_not_found_has_the_note_too() {
    let ws = crate_with(&[("src/lib.rs", "pub fn start() {}\n")]);
    let gateway = ScriptedGateway::start(|method, params| match method {
        "workspace/symbol" => json!([]),
        "prod-code/busy" if params["method"] == "workspace/symbol" => {
            json!({ "title": "rebuilding its index", "for_ms": 12_000 })
        }
        _ => Value::Null,
    })
    .await;
    let args = json!({ "symbol": "made_by_a_macro" });
    let text = text_of(gateway.addr(), &ws.root(), "code_definition", args).await;
    assert!(text.contains("no symbol named `made_by_a_macro`"), "{text}");
    assert!(
        text.contains("still rebuilding its index for 12 s"),
        "{text}"
    );
}

/// A third function of the name can be in the file that changed. That a server does not say
/// whether it is indexing is no news about a list with something in it.
#[tokio::test]
async fn a_list_of_candidates_has_the_note_too() {
    let text = list_of_candidates(true, early).await;
    assert_eq!(text.matches(NOTE).count(), 1, "{text}");
    let silent = |params: &Value, method: &str| match params["method"] == method {
        true => json!({ "title": "", "for_ms": 100, "unreported": true }),
        false => Value::Null,
    };
    let text = list_of_candidates(false, silent).await;
    assert!(!text.contains("does not say whether"), "{text}");
}

/// Two functions that the index has, or only the sources when `indexed` is false.
async fn list_of_candidates(
    indexed: bool,
    busy: impl Fn(&Value, &str) -> Value + Send + Sync + 'static,
) -> String {
    let run = "pub fn run() {}\n";
    let ws = crate_with(&[("src/a.rs", run), ("src/b.rs", run)]);
    let files = [ws.path("src/a.rs"), ws.path("src/b.rs")];
    let gateway = ScriptedGateway::start(move |method, params| match method {
        "workspace/symbol" => {
            let found = files.iter().filter(|_| indexed);
            Value::Array(
                found
                    .map(|file| answers::symbol("run", 12, file, 1, 8))
                    .collect(),
            )
        }
        "prod-code/busy" => busy(params, "workspace/symbol"),
        _ => Value::Null,
    })
    .await;
    let args = json!({ "symbol": "run" });
    let text = text_of(gateway.addr(), &ws.root(), "code_definition", args).await;
    assert!(text.contains("2 candidates"), "{text}");
    text
}
