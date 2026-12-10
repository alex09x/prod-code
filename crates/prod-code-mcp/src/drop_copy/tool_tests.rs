/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::node_tests::{answer, fake_gateway};
use prod_code_protocol::DropOutcome;
use std::path::Path;

fn text_of(result: &crate::protocol::McpToolCallResult) -> String {
    serde_json::to_string(&result.content).unwrap()
}

/// The configured checkout is gone: the call still reaches the node with the key the live
/// checkout had, and the node only that one's gossip names, and nothing but the drop (and a
/// gossip question) is sent.
#[tokio::test]
async fn code_drop_succeeds_when_the_workspace_root_no_longer_exists() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("gone-checkout");
    std::fs::create_dir_all(&root).unwrap();
    let alive_key = crate::sync::workspace_identity(&root).name;
    std::fs::remove_dir_all(&root).unwrap();

    let node = fake_gateway(answer(DropOutcome::Removed, 2048)).await;
    let learned = fake_gateway(answer(DropOutcome::NotFound, 0)).await;
    node.peers.lock().unwrap().push(learned.addr);
    // The request goes through the MCP server's own dispatcher, as an agent's call does.
    let request = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "code_drop", "arguments": {} }
    });
    let mut remote = node.addr;
    let response = crate::server::dispatch::handle_mcp_request(&mut remote, &root, request)
        .await
        .unwrap()
        .unwrap();
    let text = response["result"].to_string();
    assert_eq!(response["result"]["isError"], false, "{text}");
    assert!(
        text.contains(&format!("{}: removed, 2.0 KB freed", node.addr)),
        "{text}"
    );
    assert!(
        text.contains(&format!("{}: no such copy", learned.addr)),
        "the node the seed's gossip names is asked too: {text}"
    );
    for asked in [&node, &learned] {
        let requests = asked.requests.lock().unwrap();
        assert_eq!(requests.len(), 1, "{}", asked.addr);
        assert_eq!(requests[0].key, alive_key);
        assert!(
            asked.frames_other_than_drop_and_gossip().is_empty(),
            "{:?}",
            asked.seen
        );
    }
}

#[tokio::test]
async fn code_drop_takes_a_key_or_a_path_and_the_wait() {
    let node = fake_gateway(answer(DropOutcome::Busy, 0)).await;
    let root = Path::new("/no/such/root");
    let result = super::tool::drop_on_nodes(
        &[node.addr],
        root,
        &serde_json::json!({ "key": "app--0123abcd", "wait_secs": 7 }),
    )
    .await
    .unwrap();
    assert!(result.is_error, "busy fails the call");
    assert!(text_of(&result).contains("busy"));
    let request = node.requests.lock().unwrap()[0].clone();
    assert_eq!(
        (request.key.as_str(), request.wait_secs),
        ("app--0123abcd", 7)
    );

    let both = super::tool::drop_on_nodes(
        &[node.addr],
        root,
        &serde_json::json!({ "key": "app--0123abcd", "path": "/x" }),
    )
    .await;
    assert!(both.is_err());
    let stranger = super::tool::drop_on_nodes(
        &[node.addr],
        root,
        &serde_json::json!({ "key": "not a key" }),
    )
    .await
    .unwrap();
    assert!(stranger.is_error);
    assert_eq!(node.requests.lock().unwrap().len(), 1, "no call for it");
}
