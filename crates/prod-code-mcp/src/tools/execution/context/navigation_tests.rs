/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::{resolve_workspace_root, select_checkout};
use prod_code_testkit::Workspace;
use serde_json::json;

/// The short forms of `code_workflow` refuse a field they do not know, and the default limit of
/// a TypeScript lookup was added to them by the server itself (#2404).
#[tokio::test]
async fn a_workflow_gets_no_time_limit_the_caller_did_not_set() {
    let ts = Workspace::new(&[("package.json", "{}"), ("app.ts", "export function f() {}")]);
    for form in [
        json!({"symbol": "f", "path": "app.ts", "include": ["callers"]}),
        json!({"grep": "f", "path": "app.ts"}),
        json!({"grep": "f"}),
    ] {
        let mut args = form.clone();
        select_checkout(&ts.root(), "code_workflow", &mut args).unwrap();
        assert_eq!(args, form);

        // Nothing listens at the address, so the plan's own steps fail; the form is accepted.
        let call = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "code_workflow", "arguments": form}
        });
        let mut nowhere = "127.0.0.1:1".parse().unwrap();
        let root = ts.root();
        let reply = crate::server::dispatch::handle_mcp_request(&mut nowhere, &root, call)
            .await
            .unwrap()
            .unwrap()
            .to_string();
        assert!(!reply.contains("is not supported in the"), "{reply}");
    }
    let mut limited = json!({"symbol": "f", "include": ["callers"], "budget_ms": 50});
    select_checkout(&ts.root(), "code_workflow", &mut limited).unwrap();
    assert_eq!(limited["budget_ms"], 50, "a field the caller sent is kept");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_typescript_definitions_expire_while_queued() {
    use crate::server::dispatch::handle_mcp_request;
    use std::time::Duration;
    let ws = Workspace::new(&[("package.json", "{}"), ("app.ts", "class Writer {}")]);
    let root = ws.root().canonicalize().unwrap();
    let _writer = crate::tools::execution::workspace_mutation_lock(&root)
        .write_owned()
        .await;
    let query = |id| {
        let root = root.clone();
        async move {
            let mut addr = "127.0.0.1:1".parse().unwrap();
            let call = json!({
                "jsonrpc":"2.0", "id":id, "method":"tools/call",
                "params":{"name":"code_definition","arguments":{"symbol":"Writer"}}
            });
            let reply = handle_mcp_request(&mut addr, &root, call)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(reply["result"]["isError"], true, "{reply}");
            let text = reply["result"]["content"][0]["text"].as_str().unwrap();
            assert!(
                text.contains("queued") && text.contains("6000 ms"),
                "{text}"
            );
        }
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(query(1), query(2), query(3));
    })
    .await
    .expect("concurrent lookups must not wait in sequence behind a writer");
}

#[test]
fn interactive_definition_limits_apply_to_the_selected_project() {
    let ts = Workspace::new(&[("package.json", "{}"), ("app.ts", "export function f() {}")]);
    for mut args in [
        json!({"symbol": "Writer::#emit"}),
        json!({"symbols": ["Writer", "Writer::#emit"]}),
        json!({"path": "app.ts", "line": 1, "character": 3}),
    ] {
        resolve_workspace_root(&ts.root(), "code_definition", &mut args).unwrap();
        assert_eq!(args["budget_ms"], 6000);
    }
    let mut explicit = json!({"symbol":"Writer", "timeout_secs":30});
    resolve_workspace_root(&ts.root(), "code_definition", &mut explicit).unwrap();
    assert!(explicit.get("budget_ms").is_none());
}

#[test]
fn rust_batch_limits_the_shared_wait_but_preserves_single_lookups() {
    let rust = Workspace::new(&[("Cargo.toml", "[package]\nname='demo'\n")]);
    let mut batch = json!({"symbols": ["Remote::add", "Record", "Remote::new"]});
    resolve_workspace_root(&rust.root(), "code_definition", &mut batch).unwrap();
    assert_eq!(batch["budget_ms"], 9000);
    let mut single = json!({"symbol":"Record"});
    resolve_workspace_root(&rust.root(), "code_definition", &mut single).unwrap();
    assert!(single.get("budget_ms").is_none());
}
