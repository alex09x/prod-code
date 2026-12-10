/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `code_drop` in the tool catalog and the agent guidance.

use crate::server::dispatch::handle_mcp_request;
use std::net::SocketAddr;
use std::path::PathBuf;

async fn ask(method: &str) -> serde_json::Value {
    let mut remote: SocketAddr = "127.0.0.1:9400".parse().unwrap();
    let request = serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": {} });
    handle_mcp_request(&mut remote, &PathBuf::from("/tmp"), request)
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn the_catalog_lists_code_drop_with_a_schema_naming_its_arguments() {
    let response = ask("tools/list").await;
    let tools = response["result"]["tools"].as_array().unwrap();
    let tool = tools
        .iter()
        .find(|tool| tool["name"] == "code_drop")
        .expect("code_drop is in the catalog");
    for property in ["path", "key", "wait_secs"] {
        assert!(
            tool["inputSchema"]["properties"].get(property).is_some(),
            "the schema lacks {property}: {tool}"
        );
    }
    assert!(
        tool.get("annotations").is_none(),
        "a drop removes files, so it is not advertised as read-only"
    );
}

#[tokio::test]
async fn the_agent_guidance_describes_code_drop() {
    let response = ask("initialize").await;
    let instructions = response["result"]["instructions"].as_str().unwrap();
    assert!(instructions.contains("code_drop"), "{instructions}");
    assert!(instructions.contains("wait_secs"), "{instructions}");
    assert!(!crate::tools::execution::is_read_only_tool(
        "code_drop",
        &serde_json::json!({})
    ));
}
