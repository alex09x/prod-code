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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stale_bare_symbol_never_returns_another_function() {
    let ws = Workspace::new(&[
        ("Cargo.toml", CARGO_TOML),
        ("src/lib.rs", "pub fn helper_b() {}\n"),
    ]);
    let file = ws.path("src/lib.rs");
    let indexed = file.clone();
    let gateway = prod_code_testkit::ScriptedGateway::start(move |method, params| match method {
        "workspace/symbol" => serde_json::json!([answers::symbol("helper_b", 12, &indexed, 1, 8)]),
        "textDocument/definition" => serde_json::json!([{
            "uri": params["textDocument"]["uri"],
            "range": {"start": params["position"], "end": params["position"]}
        }]),
        _ => serde_json::Value::Null,
    })
    .await;
    std::fs::write(
        &file,
        "pub fn helper_a() { /* wrong body */ }\n\npub fn helper_b() {}\n",
    )
    .unwrap();
    let result = execute_tool(
        gateway.addr(),
        &ws.root(),
        "code_definition",
        serde_json::json!({ "symbol": "helper_b", "body": true }),
    )
    .await;
    let text = match result {
        Ok(result) => text_of(&result),
        Err(error) => format!("{error:#}"),
    };
    assert!(!text.contains("wrong body"), "{text}");
    assert!(
        text.contains("helper_b") || text.contains("index"),
        "{text}"
    );
}
