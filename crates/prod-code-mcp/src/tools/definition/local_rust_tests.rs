/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::handle_definition;
use crate::protocol::McpContentItem;
use crate::tools::symbols::type_members::type_members;
use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use serde_json::json;

#[tokio::test]
async fn concrete_impl_names_do_not_jump_to_an_unrelated_trait_or_free_function() {
    let ws = Workspace::new(&[(
        "lib.rs",
        "struct Sample;\nimpl Drop for Sample {\n fn drop(&mut self) {}\n}\n\
         impl Iterator for Sample {\n type Item = ();\n fn next(&mut self) -> Option<()> { None }\n}\n\
         fn unrelated() {}\n",
    )]);
    let path = ws.path("lib.rs");
    let gateway = ScriptedGateway::start(move |method, _| {
        if method == "textDocument/definition" {
            json!([answers::symbol("unrelated", 12, &path, 9, 4)["location"]])
        } else {
            json!([])
        }
    })
    .await;
    for (line, name) in [(3, "drop"), (7, "next")] {
        for by_name in [true, false] {
            let mut args = json!({"path":"lib.rs","line":line,"character":5,"body":by_name});
            if by_name {
                args["symbol"] = format!("Sample::{name}").into();
            }
            let reply = handle_definition(gateway.addr(), &ws.root(), &args)
                .await
                .unwrap();
            let McpContentItem::Text { text } = &reply.content[0];
            assert!(text.contains(&format!("lib.rs:{line}:5")), "{text}");
            assert!(!by_name || text.contains(&format!("fn {name}(")), "{text}");
        }
    }
}

#[tokio::test]
async fn stale_function_location_cannot_return_another_body() {
    let ws = Workspace::new(&[("lib.rs", "fn helper_a() {}\nfn helper_b() {}\n")]);
    let gateway = ScriptedGateway::start(|_, _| json!([])).await;
    let args = json!({"path":"lib.rs","line":1,"character":4,"symbol":"helper_b"});
    let result = handle_definition(gateway.addr(), &ws.root(), &args).await;
    assert!(result.unwrap_err().to_string().contains("helper_b"));
}

#[tokio::test]
async fn member_of_a_reexported_enum_uses_its_defining_module() {
    let ws = Workspace::new(&[
        ("src/lib.rs", "pub mod outer; mod unrelated;"),
        ("src/outer.rs", "pub mod inner; pub use inner::Kind;"),
        (
            "src/outer/inner.rs",
            "pub enum Kind {}\nimpl Kind {\n pub fn of() {}\n}",
        ),
        (
            "src/unrelated.rs",
            "pub enum Kind {}\nimpl Kind {\n pub fn of() {}\n}",
        ),
    ]);
    let inner = ws.path("src/outer/inner.rs");
    let unrelated = ws.path("src/unrelated.rs");
    let gateway = ScriptedGateway::start(move |method, _| match method {
        "workspace/symbol" => json!([
            answers::symbol("Kind", 10, &unrelated, 1, 10),
            answers::symbol("Kind", 10, &inner, 1, 10)
        ]),
        "textDocument/documentSymbol" => json!([answers::nested(
            answers::document_symbol("impl Kind", 23, 2, 4, 1),
            vec![answers::document_symbol("of", 6, 3, 3, 9)]
        )]),
        _ => json!(null),
    })
    .await;
    let hits = type_members(
        gateway.addr(),
        &ws.root(),
        &["crate", "outer", "Kind"],
        "of",
        None,
    )
    .await
    .unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].path, ws.path("src/outer/inner.rs"));
}
