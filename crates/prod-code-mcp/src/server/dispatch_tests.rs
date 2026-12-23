/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `tools/call` on the paths where the gateway is slow or gone: the call budget, and the search
//! for another node that a connection failure sets off.

use super::dispatch::{
    MAX_TOOL_CALL_TIMEOUT, MCP_TOOL_CALL_TIMEOUT, handle_mcp_request_with,
    resolve_tool_call_timeout,
};
use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{ProdCodeCodec, StatusResponse, WireMessage};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_util::codec::Framed;

const REPORT_HINT: &str =
    "\n\n💡 If this is an unexpected error or a bug in prod-code, please report it:";

fn status() -> StatusResponse {
    StatusResponse {
        server_pid: 4242,
        uptime_seconds: 3725,
        active_sessions: 1,
        loaded_workspaces: 1,
        detected_engines: vec!["rust (ra_ap_ide)".to_string()],
        memory_rss_bytes: Some(1024 * 1024),
        total_queries: 5,
        active_queries: 0,
        load_average_millis: None,
        cpu_count: Some(8),
        platform: None,
        running_commands: Vec::new(),
        host: Default::default(),
        version: None,
        git_commit: None,
        workspace_indexes: Vec::new(),
    }
}

/// A node that answers one status request, or that takes the connection and never answers.
async fn node(answers: bool) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let Ok((socket, _)) = listener.accept().await else {
            return;
        };
        let mut framed = Framed::new(socket, ProdCodeCodec::new());
        let _ = framed.next().await;
        if answers {
            let _ = framed.send(WireMessage::StatusResponse(status())).await;
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
    });
    addr
}

/// The search for another node, where none may be made.
fn never() -> Option<SocketAddr> {
    panic!("a slow gateway is not an unreachable one")
}

fn status_call(id: u64, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": { "name": "code_status", "arguments": arguments }
    })
}

#[test]
fn the_call_budget_comes_from_milliseconds_then_seconds_and_is_capped() {
    let secs = |s: u64| Duration::from_secs(s);
    let cases = [
        (json!({}), MCP_TOOL_CALL_TIMEOUT),
        (json!({ "timeout_secs": 10 }), secs(15)),
        (json!({ "timeout_secs": 0 }), MCP_TOOL_CALL_TIMEOUT),
        (json!({ "timeout_secs": "10" }), MCP_TOOL_CALL_TIMEOUT),
        (json!({ "timeout_millis": 250 }), Duration::from_millis(250)),
        (
            json!({ "timeout_millis": 250, "timeout_secs": 10 }),
            Duration::from_millis(250),
        ),
        (json!({ "timeout_millis": 0, "timeout_secs": 10 }), secs(15)),
        (json!({ "timeout_secs": u64::MAX }), MAX_TOOL_CALL_TIMEOUT),
        (json!({ "timeout_millis": u64::MAX }), MAX_TOOL_CALL_TIMEOUT),
        (json!({ "timeout_secs": 24 * 3600 }), MAX_TOOL_CALL_TIMEOUT),
    ];
    for (arguments, expected) in cases {
        assert_eq!(
            resolve_tool_call_timeout("code_definition", &arguments),
            expected,
            "{arguments}"
        );
    }
}

#[tokio::test]
async fn a_call_that_outlives_its_budget_is_answered_as_a_failed_tool() {
    let mut remote = node(false).await;
    let root = PathBuf::from("/tmp");
    let call = status_call(9, json!({ "timeout_millis": 50 }));
    let response = handle_mcp_request_with(&mut remote, &root, call, |_, _| async { never() })
        .await
        .unwrap()
        .unwrap();

    assert_eq!(response["id"], 9);
    assert_eq!(response["result"]["isError"], true);
    let text = response["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with(&format!(
            "Tool call 'code_status' timed out after 0s{REPORT_HINT}"
        )),
        "{text}"
    );
    assert!(text.contains("code_report_issue"), "{text}");
}

const FILING_DIRECTIVE: &str = "you must call `code_report_issue` before you finish your task";

#[test]
fn the_error_text_makes_filing_a_prod_code_fault_mandatory() {
    let text = super::dispatch::tool_error_text(&anyhow::anyhow!("boom"));
    assert!(text.contains(FILING_DIRECTIVE), "{text}");
    assert!(text.contains("automatically sanitizes"), "{text}");
    assert!(text.contains("rust-intelligence/issues"), "{text}");
}

#[tokio::test]
async fn the_timeout_reply_carries_the_same_mandatory_filing_directive() {
    let mut remote = node(false).await;
    let root = PathBuf::from("/tmp");
    let call = status_call(10, json!({ "timeout_millis": 50 }));
    let response = handle_mcp_request_with(&mut remote, &root, call, |_, _| async { never() })
        .await
        .unwrap()
        .unwrap();
    let text = response["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains(FILING_DIRECTIVE), "{text}");
}

#[tokio::test]
async fn an_unreachable_gateway_is_replaced_by_the_node_discovery_finds_and_the_call_retried() {
    let live = node(true).await;
    let dead: SocketAddr = "127.0.0.1:1".parse().unwrap();
    let mut remote = dead;
    let root = PathBuf::from("/tmp");
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = asked.clone();
    let response = handle_mcp_request_with(
        &mut remote,
        &root,
        status_call(3, json!({})),
        move |old, search_root| {
            counted.fetch_add(1, Ordering::SeqCst);
            let expected = std::fs::canonicalize("/tmp").unwrap();
            assert_eq!((old, search_root), (dead, expected));
            async move { Some(live) }
        },
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(asked.load(Ordering::SeqCst), 1);
    assert_eq!(remote, live, "the session moves to the node that answered");
    assert_eq!(response["id"], 3);
    assert_eq!(response["result"]["isError"], false);
    let text = response["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with(&format!("⚡ prod-code Gateway Status\n• Address: {live} (")),
        "{text}"
    );
    assert!(
        text.contains("• Server PID: 4242\n• Uptime: 1h 2m 5s\n• Memory RSS: 1.00 MB"),
        "{text}"
    );
    assert!(
        text.ends_with("• Engines: rust (ra_ap_ide)\n• Status: HEALTHY"),
        "{text}"
    );
}

/// #2110: a command whose gateway cannot be reached ran nowhere, so it asks for another node like
/// any other call instead of stopping at the first address.
#[tokio::test]
async fn a_command_whose_gateway_cannot_be_reached_asks_for_another_node() {
    let checkout = tempfile::tempdir().unwrap();
    std::fs::write(
        checkout.path().join("Cargo.toml"),
        "[package]\nname = \"t\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    let dead: SocketAddr = "127.0.0.1:1".parse().unwrap();
    let mut remote = dead;
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = asked.clone();
    let call = json!({
        "jsonrpc": "2.0", "id": 5, "method": "tools/call",
        "params": { "name": "code_exec", "arguments": { "argv": ["true"] } }
    });
    let response = handle_mcp_request_with(&mut remote, checkout.path(), call, move |old, _| {
        counted.fetch_add(1, Ordering::SeqCst);
        assert_eq!(old, dead);
        async { None }
    })
    .await
    .unwrap()
    .unwrap();

    assert_eq!(asked.load(Ordering::SeqCst), 1, "{response}");
    assert_eq!(response["result"]["isError"], true);
    let text = response["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.to_lowercase().contains("connect"), "{text}");
}

#[tokio::test]
async fn without_another_node_the_connection_error_is_what_the_caller_sees() {
    let dead: SocketAddr = "127.0.0.1:1".parse().unwrap();
    let mut remote = dead;
    let root = PathBuf::from("/tmp");
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = asked.clone();
    let response = handle_mcp_request_with(
        &mut remote,
        &root,
        status_call(4, json!({})),
        move |_, _| {
            counted.fetch_add(1, Ordering::SeqCst);
            async { None }
        },
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(asked.load(Ordering::SeqCst), 1);
    assert_eq!(remote, dead);
    assert_eq!(response["result"]["isError"], true);
    let text = response["result"]["content"][0]["text"].as_str().unwrap();
    // The connection failure is named after the address, as the cause of that sentence, and the
    // report hint follows (#1958).
    assert!(
        text.starts_with(&format!("Failed to connect to gateway at {dead}: ")),
        "{text}"
    );
    assert!(
        text.to_lowercase().contains("connection refused"),
        "the cause is in the text: {text}"
    );
    assert!(text.contains(REPORT_HINT), "{text}");
}

fn budget(tool: &str, arguments: Value) -> Duration {
    resolve_tool_call_timeout(tool, &arguments)
}

#[test]
fn a_workflow_call_lasts_as_long_as_its_timeout_ms_and_a_margin() {
    let secs = Duration::from_secs;
    assert_eq!(
        budget("code_workflow", json!({"timeout_ms": 200_000})),
        secs(205)
    );
    assert_eq!(
        budget("code_workflow", json!({"timeout_ms": 600_000})),
        secs(605)
    );
    assert_eq!(
        budget("code_workflow", json!({"timeout_ms": 600_001})).as_millis(),
        605_001
    );
    assert_eq!(
        budget("code_workflow", json!({"timeout_ms": u64::MAX})),
        MAX_TOOL_CALL_TIMEOUT
    );
    for absent_or_short in [
        json!({}),
        json!({"timeout_ms": 0}),
        json!({"timeout_ms": "9"}),
        json!({"timeout_ms": 30_000}),
    ] {
        assert_eq!(
            budget("code_workflow", absent_or_short),
            MCP_TOOL_CALL_TIMEOUT
        );
    }
    assert_eq!(MCP_TOOL_CALL_TIMEOUT, secs(150));
}

#[test]
fn other_tools_keep_their_budgets() {
    assert_eq!(
        budget("code_definition", json!({"timeout_ms": 200_000})),
        MCP_TOOL_CALL_TIMEOUT
    );
    assert_eq!(
        budget("code_exec", json!({"timeout_millis": 250})),
        Duration::from_millis(250)
    );
    assert_eq!(
        budget("code_exec", json!({"timeout_secs": 10})),
        Duration::from_secs(15)
    );
}

/// A node that runs nothing: the `go test` of a package takes 160 s to answer.
async fn slow_test_node() -> (SocketAddr, Arc<tokio::sync::Notify>) {
    use prod_code_protocol::{
        ExecChunk, ExecExit, SyncProbeResponse, SyncResponse, WireMessage as W,
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let started_here = started.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let started = started_here.clone();
            tokio::spawn(async move {
                let mut wire = Framed::new(socket, ProdCodeCodec::new());
                while let Some(Ok(message)) = wire.next().await {
                    let answers = match message {
                        W::SyncProbeRequest(r) => vec![W::SyncProbeResponse(SyncProbeResponse {
                            server_workspace_root: r.client_workspace_root,
                            seeded: false,
                            files_deleted: 0,
                            missing: vec![],
                        })],
                        W::SyncRequest(r) => vec![W::SyncResponse(SyncResponse {
                            server_workspace_root: r.client_workspace_root,
                            files_updated: 0,
                            files_deleted: 0,
                            bytes_transferred: 0,
                            duration_ms: 0,
                            workspace_was_fresh: false,
                            stale_paths: vec![],
                        })],
                        W::ExecRequest(r) => {
                            let asks = r.command.iter().any(|a| a.starts_with("top=$PWD"));
                            let output = if asks {
                                "yes /bin/tool\n".repeat(r.command.len() - 4)
                            } else {
                                // A running test prints now and then; the client gives up on
                                // a command that is silent for several seconds.
                                started.notify_one();
                                for _ in 0..32 {
                                    tokio::time::sleep(Duration::from_secs(5)).await;
                                    let tick = W::ExecChunk(ExecChunk {
                                        stderr: true,
                                        data: Some(b".".to_vec()),
                                    });
                                    if wire.send(tick).await.is_err() {
                                        return;
                                    }
                                }
                                "{\"Action\":\"pass\",\"Package\":\"p\",\"Test\":\"T\"}\n".into()
                            };
                            vec![
                                W::ExecChunk(ExecChunk {
                                    stderr: false,
                                    data: Some(output.into_bytes()),
                                }),
                                W::ExecExit(ExecExit {
                                    exit_code: Some(0),
                                    duration_ms: 1,
                                    server_workspace_root: r.client_workspace_root.clone(),
                                    timed_out: false,
                                    error: None,
                                    usage: None,
                                    platform: Some("linux aarch64".into()),
                                }),
                            ]
                        }
                        _ => return,
                    };
                    for answer in answers {
                        if wire.send(answer).await.is_err() {
                            return;
                        }
                    }
                }
            });
        }
    });
    (addr, started)
}

/// Issue 2389: a `verify_changed` whose test takes 160 s was cut at 150 s, though the plan's
/// `timeout_ms` allows 200 s.
/// The clock is paused and moved by hand, one second at a time, once the node runs the test: a
/// busy task keeps the runtime from jumping it while real sockets are still being opened.
#[tokio::test(start_paused = true)]
async fn a_workflow_check_that_takes_160_s_is_not_cut_at_the_default_budget() {
    let checkout = prod_code_testkit::Workspace::new(&[
        ("svc/go.mod", "module example.com/a\n"),
        ("svc/calc/calc.go", "package calc\n"),
    ]);
    let (mut remote, started) = slow_test_node().await;
    let call = json!({
        "jsonrpc": "2.0", "id": 2389, "method": "tools/call",
        "params": { "name": "code_workflow", "arguments": {
            "structured": true, "apply": true, "timeout_ms": 200_000,
            "steps": [{"id": "v", "tool": "verify_changed", "args": {
                "files": ["svc/calc/calc.go"], "checks": ["test"], "timeout_secs": 180
            }}]
        }}
    });
    let busy = tokio::spawn(async {
        loop {
            std::thread::sleep(Duration::from_millis(1));
            tokio::task::yield_now().await;
        }
    });
    let root = checkout.root();
    let answer = tokio::spawn(async move {
        handle_mcp_request_with(&mut remote, &root, call, |_, _| async { never() }).await
    });
    started.notified().await;
    let began = tokio::time::Instant::now();
    while !answer.is_finished() {
        assert!(
            began.elapsed() < Duration::from_secs(400),
            "the call never ended"
        );
        tokio::time::advance(Duration::from_secs(1)).await;
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }
    busy.abort();
    assert!(
        began.elapsed() >= Duration::from_secs(160),
        "{:?}",
        began.elapsed()
    );
    let response = answer.await.unwrap().unwrap().unwrap();
    let result = &response["result"];
    assert_ne!(result["isError"], true, "{response}");
    let step = &result["structuredContent"]["steps"][0];
    assert_eq!(step["id"], "v", "{response}");
    assert_eq!(
        step["value"]["results"][0]["status"], "passed",
        "{response}"
    );
}
