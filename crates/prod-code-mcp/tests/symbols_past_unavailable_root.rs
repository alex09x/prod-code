/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! #2412: a repository whose root holds only Markdown files, a Swift package in one directory and
//! a Rust crate in another. The node has no Markdown server, and a name is found all the same.

use prod_code_mcp::protocol::{McpContentItem, McpToolCallResult};
use prod_code_mcp::tools::execute_tool;
use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use serde_json::{Value, json};

const MISSING_MARKDOWN: &str = "the Markdown language server did not start: Failed to execute command: marksman [\"server\"]: No such file or directory (os error 2) (no fallback: no managed backend language server for engine `markdown`)";

fn repository() -> Workspace {
    Workspace::new(&[
        ("README.md", "# Mixed\n"),
        ("docs/guide.md", "# Guide\n"),
        ("docs/more.md", "# More\n"),
        ("swift/Package.swift", "// swift-tools-version: 5.9\n"),
        (
            "swift/Sources/App/Thing.swift",
            "public final class Thing { public init() {} }\n",
        ),
        // A second declaration of the name: the sources alone do not answer for the server.
        (
            "swift/Sources/App/Box.swift",
            "enum Box {\n    struct Thing {}\n}\n",
        ),
        (
            "tool/Cargo.toml",
            "[package]\nname = \"tool\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("tool/src/lib.rs", "pub struct Other;\n"),
    ])
}

/// A node without a Markdown server, whose Swift server lists `Thing`. `refused` is what it says
/// to a session that needs the missing server.
async fn node(ws: &Workspace, refused: &'static str) -> ScriptedGateway {
    let thing = ws.root().join("swift/Sources/App/Thing.swift");
    ScriptedGateway::start(move |method, params| match method {
        "prod-code/handshake" => match params["preferred_engine"].as_str() {
            Some("swift" | "rust") => Value::Null,
            _ => json!({ "refuse_handshake": refused }),
        },
        "workspace/symbol" if params["query"] == "Thing" => {
            json!([answers::symbol("Thing", 5, &thing, 1, 20)])
        }
        "workspace/symbol" => json!([]),
        "textDocument/definition" => answers::locations(&thing, &[(1, 20)]),
        "textDocument/references" => answers::locations(&thing, &[(1, 20)]),
        _ => Value::Null,
    })
    .await
}

fn text(result: &McpToolCallResult) -> String {
    result
        .content
        .iter()
        .map(|McpContentItem::Text { text }| text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn a_name_is_looked_up_past_a_root_server_that_cannot_start() {
    let ws = repository();
    let gateway = node(&ws, MISSING_MARKDOWN).await;
    for (tool, args) in [
        ("code_symbols", json!({ "query": "Thing" })),
        ("code_definition", json!({ "symbol": "Thing" })),
        ("code_references", json!({ "symbol": "Thing" })),
    ] {
        let found = execute_tool(gateway.addr(), &ws.root(), tool, args)
            .await
            .unwrap_or_else(|error| panic!("{tool}: {error:#}"));
        let text = text(&found);
        assert!(!found.is_error, "{tool}: {text}");
        assert!(text.contains("Thing.swift"), "{tool}: {text}");
        assert!(!text.contains("did not start"), "{tool}: {text}");
    }
}

/// A name nothing has: the answer says so and names the project that was not searched.
#[tokio::test]
async fn an_unknown_name_is_not_answered_with_the_missing_server_alone() {
    let ws = repository();
    let gateway = node(&ws, MISSING_MARKDOWN).await;
    let answer = execute_tool(
        gateway.addr(),
        &ws.root(),
        "code_symbols",
        json!({ "query": "Nowhere" }),
    )
    .await
    .expect("the other projects answered");
    let text = text(&answer);
    assert!(text.contains("No symbols match `Nowhere`"), "{text}");
    assert!(text.contains("Not every project was searched"), "{text}");
    assert!(
        text.contains("Markdown language server did not start"),
        "{text}"
    );
}

/// Every other project failed as well: `code_symbols` names each of them, and a lookup that has
/// no place for that keeps the error.
#[tokio::test]
async fn servers_missing_for_every_project_are_all_named() {
    let ws = repository();
    let gateway = ScriptedGateway::start(|method, params| match method {
        "prod-code/handshake" => match params["preferred_engine"].as_str() {
            Some("swift" | "rust") => {
                json!({ "refuse_handshake": "the Swift language server did not start: sourcekit-lsp" })
            }
            _ => json!({ "refuse_handshake": MISSING_MARKDOWN }),
        },
        _ => Value::Null,
    })
    .await;
    let ask = |tool: &'static str, args: Value| {
        let (node, root) = (gateway.addr(), ws.root());
        async move { execute_tool(node, &root, tool, args).await }
    };
    let answer = ask("code_symbols", json!({ "query": "Nowhere" })).await;
    let text = text(&answer.expect("an answer that names the projects"));
    for part in [
        "No symbols match",
        "the swift project at `swift`",
        "sourcekit-lsp",
        "marksman",
    ] {
        assert!(text.contains(part), "missing {part}: {text}");
    }
    let error = ask("code_definition", json!({ "symbol": "Nowhere" })).await;
    let error = format!("{:#}", error.expect_err("no project could be asked"));
    assert!(error.contains("did not start"), "{error}");
}

/// Any other refusal is still the answer: the caller moves to another node on it.
#[tokio::test]
async fn a_refusal_for_capacity_is_still_an_error() {
    let ws = repository();
    let gateway = node(&ws, "capacity: this node has no memory for a new session").await;
    let error = execute_tool(
        gateway.addr(),
        &ws.root(),
        "code_symbols",
        json!({ "query": "Nowhere" }),
    )
    .await
    .expect_err("the refusal");
    assert!(format!("{error:#}").contains("capacity"), "{error:#}");
}
