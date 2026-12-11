/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A bare-name lookup verifies the indexed position against the current source (#2147): rows
//! inserted above a function after it was indexed must not make the lookup answer the
//! function that now sits at the old row.

use prod_code_mcp::protocol::{McpContentItem, McpToolCallResult};
use prod_code_mcp::tools::execute_tool;
use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use std::path::PathBuf;

const CARGO_TOML: &str =
    "[package]\nname = \"stale_index_fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
/// `helper_b` is at row 3 when the index answers.
const ORIGINAL: &str = "pub fn helper_a() { 1 }\n\npub fn helper_b() { 2 }\n";
/// Two rows inserted above: `helper_a` now sits at the indexed row 3.
const MOVED: &str = "// one\n// two\npub fn helper_a() { 1 }\n\npub fn helper_b() { 2 }\n";

/// Index the original fixture once so later writes leave the gateway's answer stale.
async fn gateway_indexing_helper_b(path: PathBuf) -> ScriptedGateway {
    let original = std::fs::read_to_string(&path).unwrap();
    let (line, column) = original
        .lines()
        .enumerate()
        .find_map(|(line, row)| {
            let at = row.find("helper_b(")?;
            (row[..at].trim() == "pub fn")
                .then_some((line as u32 + 1, row[..at].encode_utf16().count() as u32 + 1))
        })
        .expect("original fixture declares helper_b");
    let indexed = answers::symbol("helper_b", 12, &path, line, column);
    ScriptedGateway::start(move |method, params| match method {
        "workspace/symbol" => serde_json::json!([indexed]),
        "textDocument/definition" => serde_json::json!([{
            "uri": params["textDocument"]["uri"],
            "range": {"start": params["position"], "end": params["position"]}
        }]),
        _ => serde_json::Value::Null,
    })
    .await
}

fn text_of(result: &McpToolCallResult) -> String {
    result
        .content
        .iter()
        .map(|McpContentItem::Text { text }| text.clone())
        .collect::<Vec<_>>()
        .join("\n")
}

async fn define_helper_b(gateway: &ScriptedGateway, ws: &Workspace) -> String {
    match execute_tool(
        gateway.addr(),
        &ws.root(),
        "code_definition",
        serde_json::json!({ "symbol": "helper_b", "body": true }),
    )
    .await
    {
        Ok(result) => text_of(&result),
        Err(error) => format!("{error:#}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rows_inserted_after_indexing_do_not_answer_another_function() {
    let ws = Workspace::new(&[("Cargo.toml", CARGO_TOML), ("src/lib.rs", ORIGINAL)]);
    let lib = ws.path("src/lib.rs");
    let gateway = gateway_indexing_helper_b(lib.clone()).await;

    let before = define_helper_b(&gateway, &ws).await;
    assert!(
        before.contains(&format!("{}:3:", lib.display())),
        "{before}"
    );

    std::fs::write(&lib, MOVED).expect("rows are inserted above helper_b");
    let after = define_helper_b(&gateway, &ws).await;
    assert!(!after.contains("helper_a"), "{after}");
    assert!(
        after.contains(&format!("{}:5:", lib.display()))
            || after.contains("index is behind the source"),
        "{after}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_at_the_indexed_position_inside_another_function_is_not_the_definition() {
    let ws = Workspace::new(&[("Cargo.toml", CARGO_TOML), ("src/lib.rs", ORIGINAL)]);
    let lib = ws.path("src/lib.rs");
    let gateway = gateway_indexing_helper_b(lib.clone()).await;
    // Row 3, column 8 now holds a call of `helper_b` in the body of `helper_a`.
    std::fs::write(
        &lib,
        "pub fn helper_a() -> u32 {\n    let mut x = 1;\n  x += helper_b();\n    x\n}\n\npub fn helper_b() -> u32 { 2 }\n",
    )
    .expect("helper_b moves below a function that calls it");
    let text = define_helper_b(&gateway, &ws).await;
    assert!(text.contains(&format!("{}:7:8", lib.display())), "{text}");
    assert!(!text.contains("helper_a"), "{text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_only_in_a_comment_is_not_a_declaration() {
    let ws = Workspace::new(&[("Cargo.toml", CARGO_TOML), ("src/lib.rs", ORIGINAL)]);
    let lib = ws.path("src/lib.rs");
    let gateway = gateway_indexing_helper_b(lib.clone()).await;
    std::fs::write(
        &lib,
        "// fn helper_b() was removed\n/* pub fn helper_b() {} */\npub fn helper_a() { 1 }\nconst S: &str = \"fn helper_b\";\n",
    )
    .expect("helper_b is gone");
    let text = define_helper_b(&gateway, &ws).await;
    assert!(!text.contains("helper_a"), "{text}");
    assert!(text.contains("index is behind the source"), "{text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_struct_of_the_same_name_on_the_indexed_row_is_not_the_function() {
    let ws = Workspace::new(&[("Cargo.toml", CARGO_TOML), ("src/lib.rs", ORIGINAL)]);
    let lib = ws.path("src/lib.rs");
    let gateway = gateway_indexing_helper_b(lib.clone()).await;
    // Row 3, column 8 now declares a struct called `helper_b`; the function is at row 5.
    let moved =
        "pub fn helper_a() { 1 }\n\nstruct helper_b { x: u32 }\n\npub fn helper_b() { 2 }\n";
    std::fs::write(&lib, moved).expect("a struct takes the row of helper_b");
    let text = define_helper_b(&gateway, &ws).await;
    assert!(text.contains(&format!("{}:5:8", lib.display())), "{text}");
    assert!(!text.contains("struct helper_b"), "{text}");

    // With the function gone the struct at its row is still not the answer.
    let gone = "pub fn helper_a() { 1 }\n\nstruct helper_b { x: u32 }\n";
    std::fs::write(&lib, gone).expect("helper_b the function is gone");
    let text = define_helper_b(&gateway, &ws).await;
    assert!(text.contains("index is behind the source"), "{text}");
    assert!(!text.contains("struct helper_b"), "{text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stale_column_on_the_right_line_is_corrected() {
    let ws = Workspace::new(&[
        ("Cargo.toml", CARGO_TOML),
        ("src/lib.rs", "pub fn helper_b() {}\n"),
    ]);
    let lib = ws.path("src/lib.rs");
    let path = lib.clone();
    let gateway = ScriptedGateway::start(move |method, params| match method {
        "workspace/symbol" => serde_json::json!([answers::symbol("helper_b", 12, &path, 1, 1)]),
        "textDocument/definition" => serde_json::json!([{
            "uri": params["textDocument"]["uri"],
            "range": {"start": params["position"], "end": params["position"]}
        }]),
        _ => serde_json::Value::Null,
    })
    .await;
    let text = define_helper_b(&gateway, &ws).await;
    assert!(text.contains(&format!("{}:1:8", lib.display())), "{text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stale_column_of_a_go_method_is_corrected() {
    let ws = Workspace::new(&[
        ("go.mod", "module fixture\n\ngo 1.22\n"),
        (
            "p.go",
            "package p\n\ntype T struct{}\n\nfunc (x T) helper_b() {}\n",
        ),
    ]);
    let file = ws.path("p.go");
    let path = file.clone();
    let gateway = ScriptedGateway::start(move |method, params| match method {
        "workspace/symbol" => serde_json::json!([answers::symbol("helper_b", 6, &path, 5, 1)]),
        "textDocument/definition" => serde_json::json!([{
            "uri": params["textDocument"]["uri"],
            "range": {"start": params["position"], "end": params["position"]}
        }]),
        _ => serde_json::Value::Null,
    })
    .await;
    let text = define_helper_b(&gateway, &ws).await;
    assert!(text.contains(&format!("{}:5:12", file.display())), "{text}");
}
