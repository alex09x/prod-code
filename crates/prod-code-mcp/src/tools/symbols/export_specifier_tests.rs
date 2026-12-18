/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! #2265: an `export { name }` specifier of a plain ES module is an export site, not a second
//! definition of the function it names. The server answers the specifier as a Variable of the
//! same name, so `code_definition` and `code_outline` must not count it.

use crate::protocol::McpContentItem;
use crate::tools::execute_tool;
use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use serde_json::json;

const EXAMPLE: &str =
    "async function handleThing(params) {\n  return params;\n}\n\nexport { handleThing };\n";

/// The answer a TypeScript server gives for [`EXAMPLE`]: the declaration as a Function and the
/// specifier as a Variable (its alias kind), both named `handleThing`.
fn server_answer(
    path: std::path::PathBuf,
) -> impl Fn(&str, &serde_json::Value) -> serde_json::Value {
    move |method, _| match method {
        "workspace/symbol" => json!([
            answers::symbol("handleThing", 12, &path, 1, 16),
            answers::symbol("handleThing", 13, &path, 5, 10),
        ]),
        "textDocument/documentSymbol" => json!([
            answers::document_symbol("handleThing", 12, 1, 3, 16),
            answers::document_symbol("handleThing", 13, 5, 5, 10),
        ]),
        _ => serde_json::Value::Null,
    }
}

fn text_of(result: &crate::protocol::McpToolCallResult) -> String {
    let McpContentItem::Text { text } = &result.content[0];
    text.clone()
}

#[tokio::test]
async fn issue_2265_code_definition_resolves_past_the_export_specifier() {
    let ws = Workspace::new(&[("package.json", "{}"), ("lib/example.js", EXAMPLE)]);
    let gateway = ScriptedGateway::start(server_answer(ws.path("lib/example.js"))).await;
    let args = json!({ "symbol": "handleThing", "path": "lib/example.js" });
    let result = execute_tool(gateway.addr(), &ws.root(), "code_definition", args)
        .await
        .unwrap();
    let text = text_of(&result);
    assert!(!result.is_error, "{text}");
    assert!(!text.contains("ambiguous"), "{text}");
    assert!(
        text.contains("async function handleThing(params) {"),
        "{text}"
    );
    assert!(text.contains("return params;"), "{text}");
}

#[tokio::test]
async fn issue_2265_symbols_batch_resolves_past_the_export_specifier() {
    let ws = Workspace::new(&[("package.json", "{}"), ("lib/example.js", EXAMPLE)]);
    let gateway = ScriptedGateway::start(server_answer(ws.path("lib/example.js"))).await;
    let args = json!({ "symbols": ["handleThing"], "path": "lib/example.js" });
    let result = execute_tool(gateway.addr(), &ws.root(), "code_definition", args)
        .await
        .unwrap();
    let text = text_of(&result);
    assert!(!result.is_error, "{text}");
    assert!(!text.contains("ambiguous"), "{text}");
    assert!(
        text.contains("async function handleThing(params) {"),
        "{text}"
    );
}

#[tokio::test]
async fn issue_2265_code_outline_lists_the_function_once() {
    let ws = Workspace::new(&[("package.json", "{}"), ("lib/example.js", EXAMPLE)]);
    let gateway = ScriptedGateway::start(server_answer(ws.path("lib/example.js"))).await;
    let args = json!({ "path": "lib/example.js" });
    let result = execute_tool(gateway.addr(), &ws.root(), "code_outline", args)
        .await
        .unwrap();
    let text = text_of(&result);
    assert!(!result.is_error, "{text}");
    assert_eq!(text.matches("handleThing").count(), 1, "{text}");
    assert!(text.contains("[Function] handleThing (line 1)"), "{text}");
    assert!(!text.contains("[Variable]"), "{text}");
}

#[tokio::test]
async fn issue_2265_a_same_named_nested_member_does_not_replace_the_export_specifier() {
    let source = "import { foo } from 'other';\nexport { foo };\nclass C {\n  foo() {}\n}\n";
    let ws = Workspace::new(&[("package.json", "{}"), ("lib/nested.js", source)]);
    let path = ws.path("lib/nested.js");
    let gateway = ScriptedGateway::start(move |method, _| match method {
        "workspace/symbol" => json!([
            answers::symbol("foo", 13, &path, 2, 10),
            answers::symbol("foo", 6, &path, 4, 3),
        ]),
        _ => serde_json::Value::Null,
    })
    .await;
    let args = json!({ "symbol": "foo", "path": "lib/nested.js" });
    let result = execute_tool(gateway.addr(), &ws.root(), "code_definition", args)
        .await
        .unwrap();
    let text = text_of(&result);
    // The export is kept as a candidate beside the method, so the method is not silently chosen.
    assert!(text.contains("`foo` is ambiguous (2 candidates)"), "{text}");
    assert!(
        text.contains("[Variable] foo — lib/nested.js:2:10"),
        "{text}"
    );
    assert!(text.contains("[Method] foo — lib/nested.js:4:3"), "{text}");
}

#[tokio::test]
async fn issue_2265_two_genuine_declarations_stay_ambiguous() {
    let source =
        "function handleThing(a) {\n  return a;\n}\n\nfunction handleThing(b) {\n  return b;\n}\n";
    let ws = Workspace::new(&[("package.json", "{}"), ("lib/example.js", source)]);
    let path = ws.path("lib/example.js");
    let gateway = ScriptedGateway::start(move |method, _| match method {
        "workspace/symbol" => json!([
            answers::symbol("handleThing", 12, &path, 1, 10),
            answers::symbol("handleThing", 12, &path, 5, 10),
        ]),
        _ => serde_json::Value::Null,
    })
    .await;
    let args = json!({ "symbol": "handleThing", "path": "lib/example.js" });
    let result = execute_tool(gateway.addr(), &ws.root(), "code_definition", args)
        .await
        .unwrap();
    let text = text_of(&result);
    assert!(
        text.contains("`handleThing` is ambiguous (2 candidates)"),
        "{text}"
    );
    assert!(text.contains("lib/example.js:1:10"), "{text}");
    assert!(text.contains("lib/example.js:5:"), "{text}");
}

#[tokio::test]
async fn issue_2265_exported_only_lists_a_declared_function_once_beside_its_local_specifier() {
    let source = "function f() {}\nexport { f };\n";
    let ws = Workspace::new(&[("package.json", "{}"), ("lib/local.js", source)]);
    let gateway = ScriptedGateway::start(|method, _| match method {
        "textDocument/documentSymbol" => json!([
            answers::document_symbol("f", 12, 1, 1, 10),
            answers::document_symbol("f", 13, 2, 2, 10),
        ]),
        _ => serde_json::Value::Null,
    })
    .await;
    let args = json!({ "path": "lib/local.js", "exported_only": true });
    let result = execute_tool(gateway.addr(), &ws.root(), "code_outline", args)
        .await
        .unwrap();
    let text = text_of(&result);
    assert!(!result.is_error, "{text}");
    assert_eq!(text.matches("[Function] f (line 1)").count(), 1, "{text}");
    assert!(!text.contains("[Variable]"), "{text}");
}

#[tokio::test]
async fn issue_2265_alias_and_foreign_re_exports_stay_listed_beside_a_same_named_symbol() {
    let reexport = "export { original as foo } from './module';\nexport { bar } from './other';\n";
    let ws = Workspace::new(&[
        ("package.json", "{}"),
        ("lib/reexport.js", reexport),
        ("lib/elsewhere.js", "export function foo() {}\n"),
    ]);
    let elsewhere = ws.path("lib/elsewhere.js");
    let gateway = ScriptedGateway::start(move |method, _| match method {
        "workspace/symbol" => json!([answers::symbol("foo", 12, &elsewhere, 1, 17)]),
        "textDocument/documentSymbol" => json!([
            answers::document_symbol("foo", 13, 1, 1, 21),
            answers::document_symbol("bar", 13, 2, 2, 10),
        ]),
        _ => serde_json::Value::Null,
    })
    .await;
    let args = json!({ "path": "lib/reexport.js", "exported_only": true });
    let result = execute_tool(gateway.addr(), &ws.root(), "code_outline", args)
        .await
        .unwrap();
    let text = text_of(&result);
    assert!(!result.is_error, "{text}");
    assert!(text.contains("[Variable] foo (line 1)"), "{text}");
    assert!(text.contains("[Variable] bar (line 2)"), "{text}");
}

#[tokio::test]
async fn issue_2265_hinted_foreign_re_export_survives_an_unrelated_declaration_elsewhere() {
    let ws = Workspace::new(&[
        ("package.json", "{}"),
        ("lib/reexport.js", "export { foo } from './other';\n"),
        ("lib/elsewhere.js", "export function foo() {}\n"),
    ]);
    let reexport = ws.path("lib/reexport.js");
    let elsewhere = ws.path("lib/elsewhere.js");
    let gateway = ScriptedGateway::start(move |method, _| match method {
        "workspace/symbol" => json!([
            answers::symbol("foo", 13, &reexport, 1, 10),
            answers::symbol("foo", 12, &elsewhere, 1, 17),
        ]),
        _ => serde_json::Value::Null,
    })
    .await;
    let args = json!({ "symbol": "foo", "path": "lib/reexport.js" });
    let result = execute_tool(gateway.addr(), &ws.root(), "code_definition", args)
        .await
        .unwrap();
    let text = text_of(&result);
    assert!(!result.is_error, "{text}");
    assert!(text.contains("lib/reexport.js"), "{text}");
    assert!(!text.contains("lib/elsewhere.js"), "{text}");
}
