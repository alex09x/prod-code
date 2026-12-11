/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A node that refuses a test run for disk space before the command starts: the call moves to
//! another listed node once; with none to take it, the error says how to proceed. A start
//! failure of another kind, or a command that ran and failed, is not retried.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

use super::dispatch::handle_mcp_request_with;
use crate::cluster::pin_fake::{FakeGateway, Kind, checkout};

fn test_call() -> Value {
    json!({
        "jsonrpc": "2.0", "id": 7, "method": "tools/call",
        "params": { "name": "code_test", "arguments": {} }
    })
}

fn text_of(response: &Value) -> String {
    response["result"]["content"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// Runs a test call that starts on `first`; `other` is what the search for another node returns.
async fn call_on(first: &FakeGateway, other: Option<SocketAddr>) -> (Value, usize, SocketAddr) {
    let (_dir, root) = checkout(&[]);
    let mut remote = first.addr;
    let searches = Arc::new(AtomicUsize::new(0));
    let counted = searches.clone();
    let response = handle_mcp_request_with(&mut remote, &root, test_call(), move |_, _| {
        counted.fetch_add(1, Ordering::SeqCst);
        async move { other }
    })
    .await
    .unwrap()
    .unwrap();
    (response, searches.load(Ordering::SeqCst), remote)
}

#[tokio::test]
async fn a_refusal_for_disk_space_moves_the_call_to_the_other_node() {
    let full = FakeGateway::start(Kind::DiskFull).await;
    let roomy = FakeGateway::start(Kind::Current).await;
    let (response, searches, remote) = call_on(&full, Some(roomy.addr)).await;

    assert_eq!(searches, 1);
    assert_eq!(
        remote, roomy.addr,
        "the session moves to the node that ran it"
    );
    assert_eq!(response["result"]["isError"], false, "{response}");
    assert!(
        roomy.frames().contains(&"ExecRequest".to_string()),
        "{:?}",
        roomy.frames()
    );
    let text = text_of(&response);
    assert!(text.contains("relocated"), "{text}");
    assert!(text.contains(&roomy.addr.to_string()), "{text}");
}

#[tokio::test]
async fn without_another_node_the_refusal_names_the_node_its_space_and_what_to_do() {
    let full = FakeGateway::start(Kind::DiskFull).await;
    // No other node, and a search that finds only the refusing node itself.
    for other in [None, Some(full.addr)] {
        let (response, searches, remote) = call_on(&full, other).await;
        assert_eq!(searches, 1);
        assert_eq!(remote, full.addr);
        assert_eq!(response["result"]["isError"], true, "{response}");
        let text = text_of(&response);
        assert!(
            text.contains("node full-node has only 3.0 GB free"),
            "{text}"
        );
        assert!(text.contains(&full.addr.to_string()), "{text}");
        for step in ["Free space", "pin a different node", "add a node"] {
            assert!(text.contains(step), "{step}: {text}");
        }
        let runs = full.frames().iter().filter(|f| *f == "ExecRequest").count();
        assert!(runs >= 1, "{:?}", full.frames());
    }
}

#[tokio::test]
async fn a_second_refusal_is_reported_with_guidance_and_not_retried() {
    let first = FakeGateway::start(Kind::DiskFull).await;
    let second = FakeGateway::start(Kind::DiskFull).await;
    let (response, searches, _) = call_on(&first, Some(second.addr)).await;

    assert_eq!(searches, 1, "one search, one retry");
    assert_eq!(response["result"]["isError"], true, "{response}");
    let text = text_of(&response);
    assert!(text.contains(&second.addr.to_string()), "{text}");
    assert!(text.contains("add a node"), "{text}");
    let execs = |g: &FakeGateway| g.frames().iter().filter(|f| *f == "ExecRequest").count();
    assert_eq!((execs(&first), execs(&second)), (1, 1));
}

#[tokio::test]
async fn other_start_errors_and_failures_after_the_start_are_not_retried() {
    let spare = FakeGateway::start(Kind::Current).await;
    for kind in [Kind::CannotStart, Kind::CommandFails] {
        let first = FakeGateway::start(kind).await;
        let (response, searches, remote) = call_on(&first, Some(spare.addr)).await;
        assert_eq!(searches, 0, "no search for another node");
        assert_eq!(remote, first.addr);
        assert_eq!(response["result"]["isError"], true, "{response}");
        assert!(!text_of(&response).contains("add a node"), "{response}");
    }
    assert!(spare.frames().is_empty(), "{:?}", spare.frames());
}
