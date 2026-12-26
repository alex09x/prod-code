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
use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use serde_json::{Value, json};

/// Rust Intelligence lists every item that is called like the query since 0.6.0, modules too. In
/// prod-code itself 137 names are those of one function and of a module.
#[tokio::test]
async fn a_bare_name_is_that_of_the_function_beside_a_module_of_the_name() {
    let ws = Workspace::new(&[
        ("src/lib.rs", "mod platform;\nmod confirm;\nmod text;\n"),
        (
            "src/platform.rs",
            "pub fn platform() {}\nenum Kind { text }\n",
        ),
        ("src/confirm.rs", ""),
        ("src/text.rs", ""),
    ]);
    let (library, file) = (ws.path("src/lib.rs"), ws.path("src/platform.rs"));
    let gateway = ScriptedGateway::start(move |method, params| {
        if method != "workspace/symbol" {
            return Value::Null;
        }
        match params["query"].as_str() {
            Some("platform") => json!([
                answers::symbol("platform", 2, &library, 1, 5),
                answers::symbol("platform", 12, &file, 1, 8),
            ]),
            Some("confirm") => json!([answers::symbol("confirm", 2, &library, 2, 5)]),
            Some("text") => json!([
                answers::symbol("text", 22, &file, 2, 13),
                answers::symbol("text", 2, &library, 3, 5),
            ]),
            _ => json!([]),
        }
    })
    .await;
    let (remote, root) = (gateway.addr(), ws.root());
    let hit = resolve_symbol(remote, &root, "platform", None).await;
    assert_eq!(hit.unwrap().kind, "Function");
    let all = resolve_symbol_candidates(remote, &root, "platform", None, 3).await;
    assert_eq!(all.unwrap().len(), 1);
    // Nothing else is called like that.
    let hit = resolve_symbol(remote, &root, "confirm", None).await;
    assert_eq!(hit.unwrap().kind, "Module");
    // A variant has a path of its own, `Kind::text`.
    let hit = resolve_symbol(remote, &root, "text", None).await;
    assert_eq!(hit.unwrap().kind, "Module");
    // Whose file is named is the one that is meant.
    let library = ws.path("src/lib.rs");
    let hit = resolve_symbol(remote, &root, "platform", Some(&library)).await;
    assert_eq!(hit.unwrap().kind, "Module");
    // Who renames or deletes can mean either.
    let either = resolve_symbol_or_module(remote, &root, "platform", None).await;
    let refused = either.expect_err("ambiguous").to_string();
    assert!(refused.contains("ambiguous (2 candidates)"), "{refused}");
    let hit = resolve_symbol_or_module(remote, &root, "confirm", None).await;
    assert_eq!(hit.unwrap().kind, "Module");
}
