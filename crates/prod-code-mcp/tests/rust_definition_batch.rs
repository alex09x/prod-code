/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use prod_code_mcp::protocol::McpContentItem;
use prod_code_mcp::tools::execute_tool;
use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const MANIFEST: &str = "[package]\nname='cold_batch'\nversion='0.1.0'\nedition='2021'\n";

#[tokio::test]
async fn a_batch_of_indexed_rust_types_needs_no_second_definition_query() {
    let ws = Workspace::new(&[
        ("Cargo.toml", MANIFEST),
        (
            "src/lib.rs",
            "/// The result.\npub struct ResolvedDefinition<'a> {\n    name: &'a str,\n}\npub enum DefKind {\n    Function,\n}\nfn after() {}\n",
        ),
    ]);
    let file = ws.path("src/lib.rs");
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let gateway = ScriptedGateway::start(move |method, params| match method {
        "workspace/symbol" if params["query"] == "DefKind" => {
            json!([answers::symbol("DefKind", 10, &file, 5, 10)])
        }
        "workspace/symbol" => json!([answers::symbol("ResolvedDefinition", 23, &file, 2, 12)]),
        "textDocument/definition" => {
            counter.fetch_add(1, Ordering::SeqCst);
            json!([])
        }
        _ => json!([]),
    })
    .await;
    let reply = execute_tool(
        gateway.addr(),
        &ws.root(),
        "code_definition",
        json!({"symbols":["ResolvedDefinition","DefKind"]}),
    )
    .await
    .unwrap();
    let McpContentItem::Text { text } = &reply.content[0];
    assert_eq!(calls.load(Ordering::SeqCst), 0, "{text}");
    assert!(!reply.is_error, "{text}");
    assert!(
        text.contains("lib.rs:2:12") && text.contains("lib.rs:5:10"),
        "{text}"
    );
    assert!(
        text.contains("1 | /// The result.") && text.contains("6 |     Function,"),
        "{text}"
    );
    assert!(!text.contains("fn after"), "{text}");
}

#[tokio::test]
async fn a_rust_test_file_outline_can_answer_both_function_bodies() {
    let ws = Workspace::new(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "pub fn first() {}\n"),
        (
            "tests/check.rs",
            "#[test]\nfn first() {\n    assert!(true);\n}\n#[test]\nfn second() {}\n",
        ),
    ]);
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let gateway = ScriptedGateway::start(move |method, _| match method {
        "textDocument/documentSymbol" => json!([
            answers::document_symbol("first", 12, 2, 4, 4),
            answers::document_symbol("second", 12, 6, 6, 4)
        ]),
        "textDocument/definition" => {
            counter.fetch_add(1, Ordering::SeqCst);
            json!([])
        }
        _ => json!([]),
    })
    .await;
    for body in [true, false] {
        let reply = execute_tool(
            gateway.addr(),
            &ws.root(),
            "code_definition",
            json!({"symbols":["first","second"],"path":"tests/check.rs","body":body}),
        )
        .await
        .unwrap();
        let McpContentItem::Text { text } = &reply.content[0];
        assert_eq!(calls.load(Ordering::SeqCst), 0, "{text}");
        assert!(!reply.is_error, "{text}");
        assert!(
            text.contains("check.rs:2:4") && text.contains("check.rs:6:4"),
            "{text}"
        );
        assert_eq!(text.contains("1 | #[test]"), body);
        assert_eq!(text.contains("6 | fn second() {}"), body);
        assert!(!text.contains("pub fn first"), "{text}");
    }
}
