/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `execute_tool` end to end: every tool name is driven against a scripted gateway and the
//! rendered text is asserted, not just "it returned something". `list_tools()` itself is
//! covered by the unit tests inside `src/tools.rs`; this file is the dispatch table.
//!
//! Most tools speak only the LSP protocol and use `ScriptedGateway` from the shared harness.
//! `code_exec`, `code_check`/`code_lint`/`code_test`, `code_diagnose_failure`, `code_search`,
//! `code_shadow_run`, `code_status` and `code_source` speak other wire messages (`ExecRequest`,
//! `SearchRequest`, `ShadowRunRequest`, `StatusRequest`, `ReadFileRequest`); `mock_gateway`
//! below answers those too, alongside the same LSP script.

use futures_util::{SinkExt, StreamExt};
use prod_code_mcp::protocol::McpContentItem;
use prod_code_mcp::tools::execute_tool;
use prod_code_protocol::{
    ExecChunk, ExecExit, HandshakeResponse, PROTOCOL_VERSION, ProdCodeCodec, ReadFileResponse,
    SearchHit, SearchResponse, ShadowHypothesisResult, ShadowRunResponse, StatusResponse,
    SyncProbeResponse, SyncResponse, WireMessage,
};
use prod_code_testkit::{Answer, ScriptedGateway, Workspace, answers};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::{TcpListener, TcpStream};
use tokio_util::codec::Framed;

#[path = "tools/definition_body.rs"]
mod definition_body;
#[path = "tools/swift_rename.rs"]
mod swift_rename;
#[path = "tools/workspace_selection.rs"]
mod workspace_selection;

fn workspace() -> Workspace {
    Workspace::empty()
}

fn write(ws: &Workspace, rel: &str, text: &str) -> PathBuf {
    ws.write(rel, text)
}

fn commit(ws: &Workspace) {
    ws.commit();
}

async fn scripted_gateway(answer: Answer) -> SocketAddr {
    ScriptedGateway::start_arc(answer).await.addr()
}

fn text_of(result: &prod_code_mcp::protocol::McpToolCallResult) -> String {
    result
        .content
        .iter()
        .map(|c| match c {
            McpContentItem::Text { text } => text.clone(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The rust fixture most tools need: a package and one small function.
fn rust_workspace(source: &str) -> Workspace {
    Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"t\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("src/lib.rs", source),
    ])
}

type SyncProbeRecord = (Option<String>, Option<String>, Vec<String>);
type SyncRequestRecord = (Option<String>, Vec<String>);
type SyncProbeLog = Arc<std::sync::Mutex<Vec<SyncProbeRecord>>>;
type SyncRequestLog = Arc<std::sync::Mutex<Vec<SyncRequestRecord>>>;
type WorkspaceRootLog = Arc<std::sync::Mutex<Vec<String>>>;

/// What `code_exec`, `code_check`/`code_lint`/`code_test`, `code_search`, `code_shadow_run`,
/// `code_status` and `code_source` need beyond the LSP protocol.
#[derive(Clone)]
struct Script {
    lsp: Answer,
    exec_stdout: Vec<u8>,
    exec_stderr: Vec<u8>,
    exec_exit: Option<i32>,
    /// Delays the mock command while other gateway connections continue to be served.
    exec_delay: std::time::Duration,
    exec_started: Arc<tokio::sync::Notify>,
    /// Files the command rewrote, sent back as the gateway does for a formatter.
    exec_changes: Vec<prod_code_protocol::FileDelta>,
    /// Sends `exec_changes` only for a command with this argument, the way a linter rewrites
    /// files only in its fix mode. The client writes back only what differs from the checkout,
    /// so changes sent for every command would all land with the first one (#254).
    exec_changes_only_for: Option<&'static str>,
    sync_probe_requests: SyncProbeLog,
    sync_requests: SyncRequestLog,
    workspace_roots: WorkspaceRootLog,
    /// What the command used, as the gateway reports it from `wait4`.
    exec_usage: Option<prod_code_protocol::ExecUsage>,
    /// The node's platform, as the gateway reports it (#140).
    exec_platform: Option<String>,
    /// The environment of every command the mock was asked to run.
    exec_env: Arc<std::sync::Mutex<Vec<(String, String)>>>,
    search_hits: Vec<SearchHit>,
    shadow_results: Vec<ShadowHypothesisResult>,
    read_file: Option<Vec<u8>>,
}

impl Default for Script {
    fn default() -> Self {
        Self {
            lsp: Arc::new(|_, _| serde_json::Value::Null),
            exec_stdout: Vec::new(),
            exec_stderr: Vec::new(),
            exec_exit: Some(0),
            exec_delay: std::time::Duration::ZERO,
            exec_started: Arc::new(tokio::sync::Notify::new()),
            exec_changes: Vec::new(),
            exec_changes_only_for: None,
            sync_probe_requests: Arc::default(),
            sync_requests: Arc::default(),
            workspace_roots: Arc::default(),
            exec_usage: None,
            exec_platform: None,
            exec_env: Arc::default(),
            search_hits: Vec::new(),
            shadow_results: Vec::new(),
            read_file: Some(b"stub".to_vec()),
        }
    }
}

async fn mock_gateway(script: Script) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                return;
            };
            let script = script.clone();
            tokio::spawn(async move {
                let _ = serve_mock(socket, script).await;
            });
        }
    });
    addr
}

async fn serve_mock(socket: TcpStream, script: Script) -> anyhow::Result<()> {
    let mut framed = Framed::new(socket, ProdCodeCodec::new());
    while let Some(msg) = framed.next().await {
        match msg? {
            WireMessage::SyncProbeRequest(req) => {
                script
                    .workspace_roots
                    .lock()
                    .unwrap()
                    .push(req.client_workspace_root.clone());
                let missing: Vec<String> = req
                    .files
                    .iter()
                    .map(|file| file.relative_path.clone())
                    .collect();
                script.sync_probe_requests.lock().unwrap().push((
                    req.base_workspace_name.clone(),
                    req.seed_from.clone(),
                    missing.clone(),
                ));
                let server_workspace_root = format!(
                    "/gateway/{}",
                    req.base_workspace_name.as_deref().unwrap_or("unnamed")
                );
                framed
                    .send(WireMessage::SyncProbeResponse(SyncProbeResponse {
                        server_workspace_root,
                        seeded: false,
                        files_deleted: 0,
                        missing,
                    }))
                    .await?;
            }
            WireMessage::SyncRequest(req) => {
                let files_updated = req.files.len();
                let bytes_transferred = req
                    .files
                    .iter()
                    .filter_map(|file| file.content.as_ref())
                    .map(Vec::len)
                    .sum();
                script.sync_requests.lock().unwrap().push((
                    req.base_workspace_name.clone(),
                    req.files
                        .iter()
                        .map(|file| file.relative_path.clone())
                        .collect(),
                ));
                let server_workspace_root = format!(
                    "/gateway/{}",
                    req.base_workspace_name.as_deref().unwrap_or("unnamed")
                );
                framed
                    .send(WireMessage::SyncResponse(SyncResponse {
                        server_workspace_root,
                        files_updated,
                        files_deleted: 0,
                        bytes_transferred,
                        duration_ms: 1,
                        workspace_was_fresh: false,
                        stale_paths: Vec::new(),
                    }))
                    .await?;
            }
            WireMessage::HandshakeRequest(req) => {
                framed
                    .send(WireMessage::HandshakeResponse(HandshakeResponse {
                        protocol_version: PROTOCOL_VERSION,
                        server_pid: std::process::id(),
                        session_id: 1,
                        server_workspace_root: req.client_workspace_root,
                        detected_engine: "rust".to_string(),
                        stale_paths: Vec::new(),
                        engine_age_ms: None,
                        index_gated: false,
                        capabilities: None,
                    }))
                    .await?;
            }
            WireMessage::StatusRequest => {
                framed
                    .send(WireMessage::StatusResponse(StatusResponse {
                        server_pid: std::process::id(),
                        uptime_seconds: 7265,
                        active_sessions: 2,
                        loaded_workspaces: 1,
                        detected_engines: vec!["rust".to_string()],
                        memory_rss_bytes: Some(64 * 1024 * 1024),
                        total_queries: 42,
                        active_queries: 0,
                        load_average_millis: Some(200),
                        cpu_count: Some(4),
                        platform: None,
                        running_commands: Vec::new(),
                        host: Default::default(),
                        version: None,
                        git_commit: None,
                        workspace_indexes: Vec::new(),
                    }))
                    .await?;
            }
            WireMessage::ReadFileRequest(req) => {
                framed
                    .send(WireMessage::ReadFileResponse(ReadFileResponse {
                        path: req.path,
                        content: script.read_file.clone(),
                        truncated: false,
                        is_executable: Some(false),
                        error: if script.read_file.is_some() {
                            None
                        } else {
                            Some("no such file".to_string())
                        },
                    }))
                    .await?;
            }
            WireMessage::ExecRequest(req) => {
                script.exec_started.notify_one();
                script
                    .exec_env
                    .lock()
                    .unwrap()
                    .extend(req.env.iter().cloned());
                if !script.exec_delay.is_zero() {
                    tokio::time::sleep(script.exec_delay).await;
                }
                // In small pieces, as a long run's output arrives: a line can be split anywhere.
                for piece in script.exec_stdout.chunks(7) {
                    framed
                        .send(WireMessage::ExecChunk(ExecChunk {
                            stderr: false,
                            data: Some(piece.to_vec()),
                        }))
                        .await?;
                }
                if !script.exec_stderr.is_empty() {
                    framed
                        .send(WireMessage::ExecChunk(ExecChunk {
                            stderr: true,
                            data: Some(script.exec_stderr.clone()),
                        }))
                        .await?;
                }
                if !script.exec_changes.is_empty()
                    && script
                        .exec_changes_only_for
                        .is_none_or(|arg| req.command.iter().any(|a| a == arg))
                {
                    framed
                        .send(WireMessage::ExecChanges(prod_code_protocol::ExecChanges {
                            files: script.exec_changes.clone(),
                        }))
                        .await?;
                }
                framed
                    .send(WireMessage::ExecExit(ExecExit {
                        exit_code: script.exec_exit,
                        duration_ms: 5,
                        server_workspace_root: req.client_workspace_root,
                        timed_out: false,
                        error: None,
                        usage: script.exec_usage,
                        platform: script.exec_platform.clone(),
                    }))
                    .await?;
            }
            WireMessage::SearchRequest(req) => {
                framed
                    .send(WireMessage::SearchResponse(SearchResponse {
                        server_workspace_root: req.client_workspace_root,
                        hits: script.search_hits.clone(),
                        indexed_files: 3,
                        indexed_declarations: script.search_hits.len(),
                        took_ms: 2,
                        error: None,
                        dense: None,
                        graph_fused: None,
                    }))
                    .await?;
            }
            WireMessage::ShadowRunRequest(req) => {
                let mode = if req.in_memory {
                    "overlay-ram".to_string()
                } else {
                    "in-place".to_string()
                };
                framed
                    .send(WireMessage::ShadowRunResponse(ShadowRunResponse {
                        server_workspace_root: req.client_workspace_root,
                        mode,
                        results: script.shadow_results.clone(),
                        error: None,
                    }))
                    .await?;
            }
            WireMessage::LspPayload(json) => {
                let Ok(value) = serde_json::from_str::<serde_json::Value>(&json) else {
                    continue;
                };
                let Some(id) = value.get("id").cloned() else {
                    continue;
                };
                let method = value.get("method").and_then(|m| m.as_str()).unwrap_or("");
                let params = value
                    .get("params")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                let result = if method == "initialize" {
                    serde_json::json!({ "capabilities": { "hoverProvider": true } })
                } else {
                    (script.lsp)(method, &params)
                };
                let response = serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": result });
                framed
                    .send(WireMessage::LspPayload(response.to_string()))
                    .await?;
            }
            WireMessage::Disconnect { .. } => break,
            _ => {}
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Argument validation: every one of these returns before any network call, so a dummy,
// unreachable remote address is fine.
// ---------------------------------------------------------------------------------------

fn nowhere() -> SocketAddr {
    "127.0.0.1:1".parse().unwrap()
}

#[tokio::test]
async fn unknown_tool_name_is_reported_by_name() {
    let ws = workspace();
    let err = execute_tool(
        nowhere(),
        &ws.root(),
        "code_frobnicate",
        serde_json::json!({}),
    )
    .await
    .expect("dispatch does not fail, it answers with an error result");
    assert!(err.is_error);
    assert_eq!(text_of(&err), "Unknown tool: code_frobnicate");
}

#[tokio::test]
async fn position_tools_require_path_line_and_character() {
    let ws = workspace();
    for tool in [
        "code_definition",
        "code_references",
        "code_callers",
        "code_callees",
        "code_implementations",
        "code_hover",
        "code_type_at",
        "code_safe_delete",
    ] {
        let err = execute_tool(nowhere(), &ws.root(), tool, serde_json::json!({}))
            .await
            .expect_err(&format!("{tool} needs path/line/character"));
        assert!(
            format!("{err:#}").contains("Missing 'path' argument"),
            "{tool}: {err:#}"
        );
        let err = execute_tool(
            nowhere(),
            &ws.root(),
            tool,
            serde_json::json!({ "path": "src/lib.rs" }),
        )
        .await
        .expect_err(&format!("{tool} needs line"));
        assert!(
            format!("{err:#}").contains("Missing 'line' argument"),
            "{tool}: {err:#}"
        );
        let err = execute_tool(
            nowhere(),
            &ws.root(),
            tool,
            serde_json::json!({ "path": "src/lib.rs", "line": 1 }),
        )
        .await
        .expect_err(&format!("{tool} needs character"));
        assert!(
            format!("{err:#}").contains("Missing 'character' argument"),
            "{tool}: {err:#}"
        );
    }
}

#[tokio::test]
async fn code_rename_requires_a_new_name() {
    let ws = workspace();
    let err = execute_tool(
        nowhere(),
        &ws.root(),
        "code_rename",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 1 }),
    )
    .await
    .expect_err("new_name is required");
    assert!(format!("{err:#}").contains("Missing 'new_name' argument"));
}

#[tokio::test]
async fn code_assist_requires_an_id() {
    let ws = workspace();
    let err = execute_tool(
        nowhere(),
        &ws.root(),
        "code_assist",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 1 }),
    )
    .await
    .expect_err("id is required");
    assert!(format!("{err:#}").contains("Missing 'id' argument"));
}

#[tokio::test]
async fn code_schema_rename_requires_field_and_to() {
    let ws = workspace();
    let err = execute_tool(
        nowhere(),
        &ws.root(),
        "code_schema_rename",
        serde_json::json!({}),
    )
    .await
    .expect_err("field is required");
    assert!(format!("{err:#}").contains("Missing 'field' argument"));
    let err = execute_tool(
        nowhere(),
        &ws.root(),
        "code_schema_rename",
        serde_json::json!({ "field": "order_id" }),
    )
    .await
    .expect_err("to is required");
    assert!(format!("{err:#}").contains("Missing 'to' argument"));

    // `repos` is a list of readable paths, and it does not mix with `path` or `verify`.
    for (repos, extra, expected) in [
        (serde_json::json!("../frontend"), "", "a list of paths"),
        (serde_json::json!([1]), "", "repos takes paths"),
        (serde_json::json!(["no-such-repo"]), "", "cannot be read"),
        (serde_json::json!(["."]), "path", "drop them"),
        (serde_json::json!(["."]), "verify", "drop them"),
    ] {
        let mut args = serde_json::json!({ "field": "order_id", "to": "trade_id", "repos": repos });
        match extra {
            "path" => args["path"] = serde_json::json!("src"),
            "verify" => args["verify"] = serde_json::json!("compile"),
            _ => {}
        }
        let err = execute_tool(nowhere(), &ws.root(), "code_schema_rename", args)
            .await
            .expect_err("a bad `repos` is refused");
        assert!(format!("{err:#}").contains(expected), "{expected}: {err:#}");
    }
}

#[tokio::test]
async fn code_change_signature_requires_params() {
    let ws = workspace();
    let err = execute_tool(
        nowhere(),
        &ws.root(),
        "code_change_signature",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 1 }),
    )
    .await
    .expect_err("params is required");
    assert!(format!("{err:#}").contains("Missing 'params' argument"));
}

#[tokio::test]
async fn code_generate_fixture_requires_a_symbol() {
    let ws = workspace();
    let err = execute_tool(
        nowhere(),
        &ws.root(),
        "code_generate_fixture",
        serde_json::json!({}),
    )
    .await
    .expect_err("symbol is required");
    assert!(format!("{err:#}").contains("Missing 'symbol' argument"));
}

#[tokio::test]
async fn code_search_requires_a_query() {
    let ws = workspace();
    let err = execute_tool(nowhere(), &ws.root(), "code_search", serde_json::json!({}))
        .await
        .expect_err("query is required");
    assert!(format!("{err:#}").contains("Missing 'query' argument"));
}

#[tokio::test]
async fn code_source_requires_a_path() {
    let ws = workspace();
    let err = execute_tool(nowhere(), &ws.root(), "code_source", serde_json::json!({}))
        .await
        .expect_err("path is required");
    assert!(format!("{err:#}").contains("Missing 'path' argument"));
}

#[tokio::test]
async fn code_exec_requires_argv() {
    let ws = workspace();
    let err = execute_tool(nowhere(), &ws.root(), "code_exec", serde_json::json!({}))
        .await
        .expect_err("argv is required");
    assert!(format!("{err:#}").contains("Missing 'argv' argument"));
}

#[tokio::test]
async fn code_slice_requires_path_and_line() {
    let ws = workspace();
    let err = execute_tool(nowhere(), &ws.root(), "code_slice", serde_json::json!({}))
        .await
        .expect_err("path is required");
    assert!(format!("{err:#}").contains("Missing 'path' argument"));
    let err = execute_tool(
        nowhere(),
        &ws.root(),
        "code_slice",
        serde_json::json!({ "path": "src/lib.rs" }),
    )
    .await
    .expect_err("line is required");
    assert!(format!("{err:#}").contains("Missing 'line' argument"));
}

#[tokio::test]
async fn code_diagnostics_and_validate_edit_require_a_path_and_new_text() {
    let ws = workspace();
    let err = execute_tool(
        nowhere(),
        &ws.root(),
        "code_diagnostics",
        serde_json::json!({}),
    )
    .await
    .expect_err("path is required");
    assert!(format!("{err:#}").contains("Missing 'path' argument"));

    let err = execute_tool(
        nowhere(),
        &ws.root(),
        "code_validate_edit",
        serde_json::json!({}),
    )
    .await
    .expect_err("path is required");
    assert!(format!("{err:#}").contains("Missing 'path' argument"));

    let result = execute_tool(
        nowhere(),
        &ws.root(),
        "code_validate_edit",
        serde_json::json!({ "path": "src/lib.rs" }),
    )
    .await
    .expect("a missing new_text is reported as a tool error, not a Rust error");
    assert!(result.is_error);
    // The message goes on to name the accepted spellings (#1125).
    assert!(
        text_of(&result).starts_with("Missing 'new_text' argument"),
        "{}",
        text_of(&result)
    );
}

#[tokio::test]
async fn code_validate_edits_requires_a_non_empty_edits_list_with_path_and_new_text() {
    let ws = workspace();
    let err = execute_tool(
        nowhere(),
        &ws.root(),
        "code_validate_edits",
        serde_json::json!({}),
    )
    .await
    .expect_err("edits is required");
    assert!(format!("{err:#}").contains("Missing 'edits' argument"));

    let result = execute_tool(
        nowhere(),
        &ws.root(),
        "code_validate_edits",
        serde_json::json!({ "edits": [] }),
    )
    .await
    .expect("an empty list is a tool error");
    assert!(result.is_error);
    assert_eq!(
        text_of(&result),
        "the change touches no file that can be checked"
    );

    let err = execute_tool(
        nowhere(),
        &ws.root(),
        "code_validate_edits",
        serde_json::json!({ "edits": [ { "new_text": "x" } ] }),
    )
    .await
    .expect_err("an edit without a path is refused");
    assert!(format!("{err:#}").contains("edit without path"), "{err:#}");

    let err = execute_tool(
        nowhere(),
        &ws.root(),
        "code_validate_edits",
        serde_json::json!({ "edits": [ { "path": "src/lib.rs" } ] }),
    )
    .await
    .expect_err("an edit without new_text is refused");
    assert!(
        format!("{err:#}").contains("edit without new_text"),
        "{err:#}"
    );
}

#[tokio::test]
async fn code_validate_edits_refuses_bash_before_lsp() {
    let ws = workspace();
    let path = "scripts/deploy-mac-node.sh";
    write(&ws, path, "#!/usr/bin/env bash\nset -e\n");
    commit(&ws);

    let diff = format!(
        "--- a/{path}\n+++ b/{path}\n@@ -1,2 +1,2 @@\n #!/usr/bin/env bash\n-set -e\n+set -euo pipefail\n"
    );
    let err = execute_tool(
        nowhere(),
        &ws.root(),
        "code_validate_edits",
        serde_json::json!({ "diff": diff, "edits": [] }),
    )
    .await
    .expect_err("Bash has no semantic diagnostics engine");
    let message = format!("{err:#}");
    assert!(
        message.contains("semantic diagnostics are not supported"),
        "{message}"
    );
    assert!(!message.contains("File not found in VFS"), "{message}");
}

#[tokio::test]
async fn code_shadow_run_requires_argv_and_hypotheses() {
    let ws = workspace();
    let err = execute_tool(
        nowhere(),
        &ws.root(),
        "code_shadow_run",
        serde_json::json!({}),
    )
    .await
    .expect_err("argv is required");
    assert!(format!("{err:#}").contains("Missing 'argv' argument"));

    let result = execute_tool(
        nowhere(),
        &ws.root(),
        "code_shadow_run",
        serde_json::json!({ "argv": [] }),
    )
    .await
    .expect("an empty argv is a tool error");
    assert!(result.is_error);
    assert_eq!(text_of(&result), "'argv' is empty");

    let err = execute_tool(
        nowhere(),
        &ws.root(),
        "code_shadow_run",
        serde_json::json!({ "argv": ["cargo", "test"] }),
    )
    .await
    .expect_err("hypotheses is required");
    assert!(format!("{err:#}").contains("missing 'hypotheses' array"));
}

#[tokio::test]
async fn code_codemod_requires_a_rule_shaped_like_pattern_to_replacement() {
    let ws = workspace();
    let err = execute_tool(nowhere(), &ws.root(), "code_codemod", serde_json::json!({}))
        .await
        .expect_err("rule is required");
    assert!(format!("{err:#}").contains("Missing 'rule' argument"));

    let result = execute_tool(
        nowhere(),
        &ws.root(),
        "code_codemod",
        serde_json::json!({ "rule": "$a.unwrap()" }),
    )
    .await
    .expect("a rule without ==>> is a tool error, not a network call");
    assert!(result.is_error);
    assert!(text_of(&result).contains("pattern ==>> replacement"));

    let err = execute_tool(
        nowhere(),
        &ws.root(),
        "code_codemod",
        serde_json::json!({ "rule": "==>> x" }),
    )
    .await
    .expect_err("malformed rules must propagate as tool errors");
    assert!(format!("{err:#}").contains("pattern in rule cannot be empty"));
}

// ---------------------------------------------------------------------------------------
// Read-only navigation tools, against a plain LSP-only ScriptedGateway.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn code_symbols_lists_hits_and_reports_when_there_are_none() {
    let ws = workspace();
    let lib = write(&ws, "src/lib.rs", "pub fn record() {}\n");
    write(
        &ws,
        "Cargo.toml",
        "[package]\nname = \"t\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    commit(&ws);
    let path = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "workspace/symbol" => {
            serde_json::Value::Array(vec![answers::symbol("record", 12, &path, 1, 8)])
        }
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_symbols",
        serde_json::json!({ "query": "record" }),
    )
    .await
    .expect("the search runs");
    assert!(!result.is_error);
    let text = text_of(&result);
    assert!(text.contains("1 symbol(s) matching `record`"), "{text}");
    assert!(text.contains("[Function] record"), "{text}");
}

/// Issue #829: `code_symbols` with a prefix query like `run_lsp` returns prefix matches from the
/// root workspace directly without scanning unrelated nested projects when `projects_naming` is empty.
#[tokio::test]
async fn code_symbols_returns_prefix_matches_without_scanning_unrelated_nested_projects() {
    let ws = workspace();
    let lib = write(&ws, "src/lib.rs", "pub fn run_lsp_bridge() {}\n");
    write(
        &ws,
        "Cargo.toml",
        "[package]\nname = \"t\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    // Create an unrelated nested project
    write(&ws, "nested_go/go.mod", "module nested_go\n\ngo 1.22\n");
    write(
        &ws,
        "nested_go/helper.go",
        "package nested_go\n\nfunc helper() {}\n",
    );
    commit(&ws);

    let path = lib.clone();
    let query_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let q_clone = Arc::clone(&query_count);

    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "workspace/symbol" => {
            q_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            serde_json::Value::Array(vec![answers::symbol("run_lsp_bridge", 12, &path, 1, 8)])
        }
        _ => serde_json::Value::Null,
    }))
    .await;

    let result = execute_tool(
        remote,
        &ws.root(),
        "code_symbols",
        serde_json::json!({ "query": "run_lsp" }),
    )
    .await
    .expect("the search runs");

    assert!(!result.is_error);
    let text = text_of(&result);
    assert!(text.contains("1 symbol(s) matching `run_lsp`"), "{text}");
    assert!(text.contains("[Function] run_lsp_bridge"), "{text}");
    // Crucial: workspace/symbol was queried exactly once for the root workspace, not for nested_go
    assert_eq!(query_count.load(std::sync::atomic::Ordering::SeqCst), 1);
}

/// A case-insensitive exact match in a nested project must outrank a root prefix match.
#[tokio::test]
async fn code_symbols_finds_case_insensitive_exact_nested_match() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"root\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("src/lib.rs", "pub fn foobar() {}\n"),
        ("nested_go/go.mod", "module nested_go\n\ngo 1.22\n"),
        (
            "nested_go/helper.go",
            "package nested_go\n\nfunc Foo() {}\n",
        ),
    ]);
    let root_path = ws.root().join("src/lib.rs");
    let nested_path = ws.root().join("nested_go/helper.go");
    let query_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let q_clone = Arc::clone(&query_count);
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "workspace/symbol" => {
            let index = q_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if index == 0 {
                serde_json::Value::Array(vec![answers::symbol("foobar", 12, &root_path, 1, 8)])
            } else {
                serde_json::Value::Array(vec![answers::symbol("Foo", 12, &nested_path, 2, 6)])
            }
        }
        _ => serde_json::Value::Null,
    }))
    .await;

    let result = execute_tool(
        remote,
        &ws.root(),
        "code_symbols",
        serde_json::json!({ "query": "foo" }),
    )
    .await
    .expect("the nested exact search runs");
    assert!(!result.is_error);
    let text = text_of(&result);
    assert!(text.contains("[Function] Foo"), "{text}");
    assert!(text.contains("[Function] foobar"), "{text}");
    assert_eq!(query_count.load(std::sync::atomic::Ordering::SeqCst), 2);
}

/// Issue #829: MCP `tools/call` aborts early with a typed error when tool call exceeds timeout budget.
#[tokio::test]
async fn tools_call_times_out_with_typed_error_under_budget() {
    let ws = workspace();
    write(
        &ws,
        "Cargo.toml",
        "[package]\nname = \"t\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(&ws, "src/lib.rs", "pub fn a() {}\n");
    commit(&ws);

    // Leave the definition unanswered without blocking the runtime's deadline timer.
    let remote = scripted_gateway(Arc::new(|method, _| {
        if method == "textDocument/definition" {
            serde_json::json!({ "prod-code/no-response": true })
        } else {
            serde_json::Value::Null
        }
    }))
    .await;

    let mut remote_addr = remote;
    let req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "code_definition",
            "arguments": {
                "path": "src/lib.rs",
                "line": 1,
                "character": 8,
                "timeout_secs": 1
            }
        }
    });

    let resp = prod_code_mcp::handle_mcp_request(&mut remote_addr, &ws.root(), req)
        .await
        .expect("handle request");

    let resp_val = resp.expect("response present");
    let is_error = resp_val
        .pointer("/result/isError")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    assert!(is_error, "response must be an error: {resp_val}");
    let text = resp_val
        .pointer("/result/content/0/text")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    assert!(
        text.contains("code_definition did not finish within 1000 ms"),
        "{text}"
    );
}

/// Issue #1065: caller-supplied `timeout_secs` governs tool execution and is not clamped to 150s.
#[test]
fn resolve_tool_call_timeout_honors_caller_override_or_defaults_to_mcp_ceiling() {
    use prod_code_mcp::{MAX_TOOL_CALL_TIMEOUT, MCP_TOOL_CALL_TIMEOUT, resolve_tool_call_timeout};

    // Default when omitted
    assert_eq!(
        resolve_tool_call_timeout(&serde_json::json!({})),
        MCP_TOOL_CALL_TIMEOUT
    );

    // Short valid timeouts are preserved (with +5s margin)
    assert_eq!(
        resolve_tool_call_timeout(&serde_json::json!({ "timeout_secs": 10 })),
        std::time::Duration::from_secs(15)
    );

    // Zero timeout safely falls back to default
    assert_eq!(
        resolve_tool_call_timeout(&serde_json::json!({ "timeout_secs": 0 })),
        MCP_TOOL_CALL_TIMEOUT
    );

    // Long background timeouts are preserved
    assert_eq!(
        resolve_tool_call_timeout(&serde_json::json!({ "timeout_secs": 180 })),
        std::time::Duration::from_secs(185)
    );
    assert_eq!(
        resolve_tool_call_timeout(&serde_json::json!({ "timeout_secs": 2400 })),
        std::time::Duration::from_secs(2405)
    );

    // Extreme timeouts are safely clamped to MAX_TOOL_CALL_TIMEOUT (24 hours)
    assert_eq!(
        resolve_tool_call_timeout(&serde_json::json!({ "timeout_secs": u64::MAX })),
        MAX_TOOL_CALL_TIMEOUT
    );

    // Invalid non-integer types safely fall back to default
    assert_eq!(
        resolve_tool_call_timeout(&serde_json::json!({ "timeout_secs": "unlimited" })),
        MCP_TOOL_CALL_TIMEOUT
    );
}

#[tokio::test]
async fn code_definition_reports_locations_or_says_there_are_none() {
    let ws = workspace();
    let lib = write(&ws, "src/lib.rs", "pub fn a() {}\n");
    write(&ws, "src/empty.rs", "// no declarations\n");
    commit(&ws);
    let path = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "textDocument/definition" => answers::locations(&path, &[(3, 5)]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
    )
    .await
    .expect("the query runs");
    assert!(
        text_of(&result).contains("Definition:"),
        "{}",
        text_of(&result)
    );
    assert!(text_of(&result).contains(":3:5"), "{}", text_of(&result));

    let empty_remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/definition" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let none = execute_tool(
        empty_remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
    )
    .await
    .expect("the query runs");
    assert!(text_of(&none).contains("syntax-only"), "{}", text_of(&none));
    assert!(text_of(&none).contains("pub fn a() {}"));
    let absent = execute_tool(
        empty_remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({ "path": "src/empty.rs", "line": 1, "character": 1 }),
    )
    .await
    .expect("the empty-file query runs");
    assert_eq!(text_of(&absent), "No definition found.");
}

#[tokio::test]
async fn code_definition_reads_location_links_as_arrays_and_single_objects() {
    let ws = rust_workspace("pub fn target() {}\n");
    let lib = ws.path("src/lib.rs");
    let target_uri = format!("file://{}", lib.display());
    let array_uri = target_uri.clone();
    let array_remote = scripted_gateway(Arc::new(move |method, _| match method {
        "textDocument/definition" => serde_json::json!([{
            "targetUri": array_uri,
            "targetSelectionRange": {
                "start": { "line": 6, "character": 10 },
                "end": { "line": 6, "character": 16 }
            }
        }]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let array = execute_tool(
        array_remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
    )
    .await
    .expect("an array LocationLink is rendered");
    assert!(text_of(&array).contains(&format!("{target_uri}:7:11")));

    let single_uri = target_uri.clone();
    let single_remote = scripted_gateway(Arc::new(move |method, _| match method {
        "textDocument/definition" => serde_json::json!({
            "targetUri": single_uri,
            "targetSelectionRange": {
                "start": { "line": 9, "character": 12 },
                "end": { "line": 9, "character": 18 }
            }
        }),
        _ => serde_json::Value::Null,
    }))
    .await;
    let single = execute_tool(
        single_remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
    )
    .await
    .expect("a single LocationLink is rendered");
    assert!(text_of(&single).contains(&format!("{target_uri}:10:13")));
}

#[tokio::test]
async fn code_references_counts_hits_and_says_when_there_are_none() {
    let ws = workspace();
    let lib = write(&ws, "src/lib.rs", "pub fn a() {}\n");
    commit(&ws);
    let path = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "textDocument/references" => answers::locations(&path, &[(2, 1), (5, 3)]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_references",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
    )
    .await
    .expect("the query runs");
    assert!(
        text_of(&result).contains("Found 2 reference(s)"),
        "{}",
        text_of(&result)
    );

    let empty_remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/references" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let none = execute_tool(
        empty_remote,
        &ws.root(),
        "code_references",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
    )
    .await
    .expect("the query runs");
    assert_eq!(
        text_of(&none),
        "No references found.\n(the position is on `a`; the line reads `pub fn a() {}`)"
    );
}

#[tokio::test]
async fn code_references_respects_limit_and_provides_refactoring_tip() {
    let ws = workspace();
    let lib = write(&ws, "src/lib.rs", "pub fn target_func() {}\n");
    commit(&ws);
    let path = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "textDocument/references" => answers::locations(&path, &[(2, 1), (5, 3), (8, 4)]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_references",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8, "limit": 2 }),
    )
    .await
    .expect("the query runs");

    let text = text_of(&result);
    assert!(text.contains("Found 3 reference(s):"), "{text}");
    assert!(
        text.contains("display capped at first 2 of 3 references"),
        "{text}"
    );
    assert!(text.contains("💡 Refactoring Tip:"), "{text}");
    assert!(text.contains("code_rename"), "{text}");

    let result_default = execute_tool(
        remote,
        &ws.root(),
        "code_references",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
    )
    .await
    .expect("query without limit succeeds");
    let text_default = text_of(&result_default);
    assert!(
        !text_default.contains("showing first"),
        "should not truncate when limit is omitted: {text_default}"
    );
    assert!(
        text_default.contains("💡 Refactoring Tip:"),
        "{text_default}"
    );
}

#[tokio::test]
async fn code_callers_and_callees_walk_the_call_hierarchy() {
    let ws = workspace();
    let lib = write(
        &ws,
        "src/lib.rs",
        "pub fn callee() {}\n\npub fn caller() {\n    callee();\n}\n",
    );
    commit(&ws);
    let path = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "textDocument/prepareCallHierarchy" => serde_json::json!([
            { "name": "callee", "uri": format!("file://{}", path.display()),
              "selectionRange": { "start": { "line": 0, "character": 7 }, "end": { "line": 0, "character": 13 } } }
        ]),
        "callHierarchy/incomingCalls" => serde_json::json!([
            { "from": { "name": "caller", "uri": format!("file://{}", path.display()),
                        "selectionRange": { "start": { "line": 2, "character": 7 }, "end": { "line": 2, "character": 13 } } },
              "fromRanges": [ { "start": { "line": 3, "character": 4 }, "end": { "line": 3, "character": 10 } } ] }
        ]),
        "callHierarchy/outgoingCalls" => serde_json::json!([]),
        _ => {
            let _ = params;
            serde_json::Value::Null
        }
    }))
    .await;
    let callers = execute_tool(
        remote,
        &ws.root(),
        "code_callers",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
    )
    .await
    .expect("callers run");
    let text = text_of(&callers);
    assert!(text.contains("`callee`: 1 caller(s)"), "{text}");
    assert!(text.contains("caller"), "{text}");

    let callees = execute_tool(
        remote,
        &ws.root(),
        "code_callees",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
    )
    .await
    .expect("callees run");
    assert!(
        text_of(&callees).contains("`callee`: 0 callee(s)"),
        "{}",
        text_of(&callees)
    );
}

/// `depth` walks the callers of the callers. `mid` calls `leaf`, `top` and `leaf` call `mid`:
/// the tree reaches `top`, and `leaf` appears again under `mid`, marked, not expanded a second
/// time.
#[tokio::test]
async fn code_callers_to_a_depth_is_a_tree_that_ends_at_recursion() {
    let ws = workspace();
    let lib = write(
        &ws,
        "src/lib.rs",
        "pub fn leaf() {\n    mid();\n}\n\npub fn mid() {\n    leaf();\n}\n\npub fn top() {\n    mid();\n}\n",
    );
    commit(&ws);
    let uri = format!("file://{}", lib.display());
    let item = |name: &str, line: u32| {
        serde_json::json!({ "name": name, "uri": uri.clone(),
            "selectionRange": { "start": { "line": line, "character": 7 }, "end": { "line": line, "character": 10 } } })
    };
    let edge = |name: &str, line: u32, call: u32| {
        serde_json::json!({ "from": item(name, line),
            "fromRanges": [ { "start": { "line": call, "character": 4 }, "end": { "line": call, "character": 7 } } ] })
    };
    let answers = (
        serde_json::json!([item("leaf", 0)]),
        serde_json::json!([edge("mid", 4, 5)]),
        serde_json::json!([edge("leaf", 0, 1), edge("top", 8, 9)]),
    );
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "textDocument/prepareCallHierarchy" => answers.0.clone(),
        "callHierarchy/incomingCalls" => {
            match params.pointer("/item/name").and_then(|n| n.as_str()) {
                Some("leaf") => answers.1.clone(),
                Some("mid") => answers.2.clone(),
                _ => serde_json::json!([]),
            }
        }
        _ => serde_json::Value::Null,
    }))
    .await;
    let at = |depth: u64| serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8, "depth": depth });
    let tree = text_of(
        &execute_tool(remote, &ws.root(), "code_callers", at(3))
            .await
            .expect("callers run"),
    );
    let u = format!("file://{}", lib.display());
    assert_eq!(
        tree,
        format!(
            "`leaf`: 1 caller(s), 3 in all to depth 3\n  \
             • mid  {u}:5:8  [call sites: 6:5]\n    \
             • leaf  {u}:1:8  [call sites: 2:5]  (shown above)\n    \
             • top  {u}:9:8  [call sites: 10:5]"
        )
    );
    // Depth 1 is the direct callers only, as before.
    let direct = text_of(
        &execute_tool(remote, &ws.root(), "code_callers", at(1))
            .await
            .expect("callers run"),
    );
    assert_eq!(
        direct,
        format!("`leaf`: 1 caller(s)\n  • mid  {u}:5:8  [call sites: 6:5]")
    );
}

/// A Rust type's supertypes: the derives from its attributes (a built-in one and a macro's),
/// and the trait of a written impl; the inherent impl is not one. A trait's are its bounds.
#[tokio::test]
async fn code_supertypes_reads_derives_impls_and_supertraits() {
    let ws = workspace();
    let lib = write(
        &ws,
        "src/lib.rs",
        "#[derive(Clone, serde::Serialize)]\npub struct Cache;\n\nimpl Default for Cache {\n    fn default() -> Self { Cache }\n}\n\nimpl Cache {}\n\npub trait Store: Send + Sync {}\n",
    );
    commit(&ws);
    let uri = format!("file://{}", lib.display());
    let at = |line: u32, character: u32| {
        serde_json::json!({ "uri": uri.clone(), "range": {
            "start": { "line": line, "character": character }, "end": { "line": line, "character": character + 5 } } })
    };
    let answers = (
        at(1, 11),
        serde_json::json!([at(0, 9), at(1, 11), at(3, 17), at(7, 5)]),
    );
    let remote = scripted_gateway(Arc::new(move |method, params| {
        let line = params.pointer("/position/line").and_then(|l| l.as_u64());
        match (method, line) {
            ("textDocument/definition", Some(1)) => answers.0.clone(),
            ("textDocument/definition", Some(9)) => serde_json::json!([]),
            ("textDocument/implementation", Some(1)) => answers.1.clone(),
            _ => serde_json::Value::Null,
        }
    }))
    .await;
    let cache = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_supertypes",
            serde_json::json!({ "path": "src/lib.rs", "line": 2, "character": 12 }),
        )
        .await
        .expect("supertypes run"),
    );
    assert_eq!(
        cache,
        "`Cache` implements 3 trait(s):\n  • Clone  (derived)  src/lib.rs:1:10\n  • Default  src/lib.rs:4:18\n  • serde::Serialize  (derived)  src/lib.rs:1:17"
    );
    let store = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_supertypes",
            serde_json::json!({ "path": "src/lib.rs", "line": 10, "character": 11 }),
        )
        .await
        .expect("supertypes run"),
    );
    assert_eq!(
        store,
        "`Store` requires 2 supertrait(s):\n  • Send\n  • Sync"
    );
}

/// Another language's server is asked for its type hierarchy, and one without it is named.
#[tokio::test]
async fn code_supertypes_asks_other_servers_for_their_type_hierarchy() {
    let ws = workspace();
    let go = write(&ws, "shape.go", "package shape\n\ntype Square struct{}\n");
    commit(&ws);
    let uri = format!("file://{}", go.display());
    let item = serde_json::json!({ "name": "Square", "kind": 23, "uri": uri.clone(),
        "range": { "start": { "line": 2, "character": 5 }, "end": { "line": 2, "character": 11 } },
        "selectionRange": { "start": { "line": 2, "character": 5 }, "end": { "line": 2, "character": 11 } } });
    let shape = serde_json::json!([{ "name": "Shape", "kind": 11, "uri": uri.clone(),
        "range": { "start": { "line": 9, "character": 5 }, "end": { "line": 9, "character": 10 } },
        "selectionRange": { "start": { "line": 9, "character": 5 }, "end": { "line": 9, "character": 10 } } }]);
    let item1 = item.clone();
    let shape1 = shape.clone();
    let remote = scripted_gateway(Arc::new(move |method, params| {
        match (
            method,
            params.pointer("/position/line").and_then(|l| l.as_u64()),
        ) {
            ("textDocument/prepareTypeHierarchy", Some(2)) => serde_json::json!([item1.clone()]),
            ("textDocument/prepareTypeHierarchy", _) => serde_json::Value::Null,
            ("typeHierarchy/supertypes", _) => shape1.clone(),
            _ => serde_json::Value::Null,
        }
    }))
    .await;
    let found = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_supertypes",
            serde_json::json!({ "path": "shape.go", "line": 3, "character": 6 }),
        )
        .await
        .expect("supertypes run"),
    );
    assert_eq!(
        found,
        "`Square` has 1 supertype(s):\n  • Shape  shape.go:10:6"
    );

    let item2 = item.clone();
    let shape2 = shape.clone();
    let object = serde_json::json!([{ "name": "Object", "kind": 11, "uri": uri.clone(),
        "range": { "start": { "line": 14, "character": 5 }, "end": { "line": 14, "character": 11 } },
        "selectionRange": { "start": { "line": 14, "character": 5 }, "end": { "line": 14, "character": 11 } } }]);
    let remote_depth = scripted_gateway(Arc::new(move |method, params| {
        match (
            method,
            params.pointer("/position/line").and_then(|l| l.as_u64()),
            params.pointer("/item/name").and_then(|n| n.as_str()),
        ) {
            ("textDocument/prepareTypeHierarchy", Some(2), _) => serde_json::json!([item2.clone()]),
            ("typeHierarchy/supertypes", _, Some("Square")) => shape2.clone(),
            ("typeHierarchy/supertypes", _, Some("Shape")) => object.clone(),
            ("typeHierarchy/supertypes", _, Some("Object")) => serde_json::json!([]),
            _ => serde_json::Value::Null,
        }
    }))
    .await;
    let found_depth = text_of(
        &execute_tool(
            remote_depth,
            &ws.root(),
            "code_supertypes",
            serde_json::json!({ "path": "shape.go", "line": 3, "character": 6, "depth": 2 }),
        )
        .await
        .expect("supertypes depth run"),
    );
    assert_eq!(
        found_depth,
        "`Square` has 1 supertype(s), 2 in all to depth 2:\n  • Shape  shape.go:10:6\n    • Object  shape.go:15:6"
    );
    let none = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_supertypes",
            serde_json::json!({ "path": "shape.go", "line": 1, "character": 1 }),
        )
        .await
        .expect("supertypes run"),
    );
    assert!(none.starts_with("No type hierarchy at"), "{none}");
}

#[tokio::test]
async fn code_callers_reports_no_function_at_position() {
    let ws = workspace();
    write(&ws, "src/lib.rs", "// comment\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/prepareCallHierarchy" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_callers",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 1 }),
    )
    .await
    .expect("the query runs");
    assert!(
        text_of(&result).contains("No function at"),
        "{}",
        text_of(&result)
    );
}

#[tokio::test]
async fn code_implementations_lists_locations_or_says_there_are_none() {
    let ws = workspace();
    let lib = write(&ws, "src/lib.rs", "pub trait Shape {}\n");
    commit(&ws);
    let path = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "textDocument/implementation" => answers::locations(&path, &[(4, 1)]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_implementations",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 11 }),
    )
    .await
    .expect("the query runs");
    assert!(
        text_of(&result).contains("Found 1 implementation(s)"),
        "{}",
        text_of(&result)
    );

    let empty_remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/implementation" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let none = execute_tool(
        empty_remote,
        &ws.root(),
        "code_implementations",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 11 }),
    )
    .await
    .expect("the query runs");
    assert_eq!(text_of(&none), "No implementations found.");
}

#[tokio::test]
async fn code_outline_lists_symbols_and_hides_locals_by_default() {
    let ws = workspace();
    write(
        &ws,
        "src/lib.rs",
        "pub fn a() {\n    let x = 1;\n}\n\npub static COUNT: u32 = 1;\n",
    );
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        // The analyzer reports a local and a top-level `static` with the same kind, 13.
        "textDocument/documentSymbol" => serde_json::json!([
            answers::document_symbol("a", 12, 1, 3, 8),
            { "name": "x", "kind": 13,
              "range": { "start": { "line": 1, "character": 4 }, "end": { "line": 1, "character": 14 } } },
            { "name": "COUNT", "kind": 13,
              "range": { "start": { "line": 4, "character": 0 }, "end": { "line": 4, "character": 26 } } }
        ]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_outline",
        serde_json::json!({ "path": "src/lib.rs" }),
    )
    .await
    .expect("the outline runs");
    let text = text_of(&result);
    assert!(text.contains("[Function] a (line 1)"), "{text}");
    assert!(!text.contains("[Variable] x"), "locals are hidden: {text}");
    assert!(
        text.contains("[Variable] COUNT (line 5)"),
        "a static is not a local: {text}"
    );
    assert!(text.contains("1 local variable(s) hidden"), "{text}");

    let with_locals = execute_tool(
        remote,
        &ws.root(),
        "code_outline",
        serde_json::json!({ "path": "src/lib.rs", "include_locals": true }),
    )
    .await
    .expect("the outline runs");
    assert!(text_of(&with_locals).contains("[Variable] x"));
}

#[tokio::test]
async fn code_outline_outlines_a_directory_skipping_files_it_cannot_outline() {
    let ws = workspace();
    write(&ws, "src/pkg/a.rs", "pub fn alpha() {}\n");
    write(&ws, "src/pkg/b.rs", "pub fn beta() {}\n");
    write(&ws, "src/pkg/README.md", "# Package\nDocs.\n");
    commit(&ws);

    let remote = scripted_gateway(Arc::new(|method, params| match method {
        "textDocument/documentSymbol" => {
            let uri = params
                .get("textDocument")
                .and_then(|t| t.get("uri"))
                .and_then(|u| u.as_str())
                .unwrap_or("");
            if uri.ends_with("a.rs") {
                serde_json::json!([answers::document_symbol("alpha", 12, 1, 1, 15)])
            } else if uri.ends_with("b.rs") {
                serde_json::json!([answers::document_symbol("beta", 12, 1, 1, 14)])
            } else if uri.ends_with("README.md") {
                // What rust-analyzer answered for Markdown it had parsed as Rust (#247).
                serde_json::json!([answers::document_symbol("or", 11, 80, 80, 13)])
            } else {
                serde_json::Value::Null
            }
        }
        _ => serde_json::Value::Null,
    }))
    .await;

    let result = execute_tool(
        remote,
        &ws.root(),
        "code_outline",
        serde_json::json!({ "path": "src/pkg" }),
    )
    .await
    .expect("the outline runs");

    let text = text_of(&result);
    assert!(text.contains("Outline for src/pkg/a.rs:"), "{text}");
    assert!(text.contains("[Function] alpha (line 1)"), "{text}");
    assert!(text.contains("Outline for src/pkg/b.rs:"), "{text}");
    assert!(text.contains("[Function] beta (line 1)"), "{text}");
    assert!(!text.contains("README"), "{text}");
    assert!(text.contains("2 file(s) outlined, 1 skipped"), "{text}");
}

#[tokio::test]
async fn swift_callers_explains_when_the_server_has_no_call_hierarchy() {
    let ws = Workspace::new(&[
        ("Package.swift", "// swift-tools-version: 5.9\n"),
        (
            "Sources/App/TerminalController.swift",
            "struct TerminalController {\n    func newWindow() {}\n}\n",
        ),
    ]);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/prepareCallHierarchy" => serde_json::Value::Null,
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_callers",
        serde_json::json!({
            "path": "Sources/App/TerminalController.swift",
            "line": 2,
            "character": 10
        }),
    )
    .await
    .expect("the Swift capability limitation should be actionable");
    let text = text_of(&result);
    assert!(
        text.contains("Swift language server returned no call hierarchy"),
        "{text}"
    );
    assert!(text.contains("code_references"), "{text}");
    assert!(!text.starts_with("No function"), "{text}");
}

#[tokio::test]
async fn code_hover_and_type_at_render_markdown_or_say_there_is_none() {
    let ws = workspace();
    write(&ws, "src/lib.rs", "pub fn a() {}\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/hover" => answers::hover("```rust\npub fn a()\n```"),
        _ => serde_json::Value::Null,
    }))
    .await;
    let hover = execute_tool(
        remote,
        &ws.root(),
        "code_hover",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
    )
    .await
    .expect("hover runs");
    assert!(
        text_of(&hover).contains("pub fn a()"),
        "{}",
        text_of(&hover)
    );

    let type_at = execute_tool(
        remote,
        &ws.root(),
        "code_type_at",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
    )
    .await
    .expect("type_at is an alias for hover");
    assert!(text_of(&type_at).contains("pub fn a()"));

    let empty_remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/hover" => serde_json::Value::Null,
        _ => serde_json::Value::Null,
    }))
    .await;
    let none = execute_tool(
        empty_remote,
        &ws.root(),
        "code_hover",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
    )
    .await
    .expect("hover runs");
    assert_eq!(text_of(&none), "No hover information available.");
}

// ---------------------------------------------------------------------------------------
// Symbol resolution (`symbol` instead of path/line/character), shared by many tools.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn a_symbol_argument_is_resolved_before_the_tool_runs() {
    let ws = workspace();
    let lib = write(&ws, "src/lib.rs", "pub fn record() {}\n");
    commit(&ws);
    let path = lib.clone();
    let def_path = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "workspace/symbol" => {
            serde_json::Value::Array(vec![answers::symbol("record", 12, &path, 1, 8)])
        }
        "textDocument/definition" => answers::locations(&def_path, &[(9, 1)]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({ "symbol": "record" }),
    )
    .await
    .expect("the symbol resolves and the definition query runs");
    assert!(text_of(&result).contains(":9:1"), "{}", text_of(&result));
}

/// The first `workspace/symbol` is answered empty by a server that does not report its indexing,
/// the search asks again, finds the symbol, and the tool answers: the empty first answer was about
/// the lookup, and the answer does not say that an empty list is not proven final (#1969).
#[tokio::test]
async fn an_empty_lookup_on_the_way_does_not_mark_an_answer_that_was_found() {
    let ws = workspace();
    let lib = write(&ws, "src/lib.rs", "pub fn record() {}\n");
    commit(&ws);
    let path = lib.clone();
    let def_path = lib.clone();
    let symbol_answers = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let notes_given = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        // The first question about symbols carries the note of a server that does not report.
        "prod-code/busy"
            if params["method"] == "workspace/symbol"
                && notes_given.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 =>
        {
            serde_json::json!({ "title": "not reporting", "unreported": true, "for_ms": 1000 })
        }
        "workspace/symbol" => {
            if symbol_answers.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                serde_json::json!([])
            } else {
                serde_json::Value::Array(vec![answers::symbol("record", 12, &path, 1, 8)])
            }
        }
        "textDocument/definition" => answers::locations(&def_path, &[(9, 1)]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({ "symbol": "record" }),
    )
    .await
    .expect("the symbol resolves and the definition query runs");
    let text = text_of(&result);
    assert!(text.contains(":9:1"), "{text}");
    assert!(!text.contains("not proven final"), "{text}");
    assert!(
        result
            .structured_content
            .as_ref()
            .is_none_or(|data| data.get("answer_final").is_none()),
        "{:?}",
        result.structured_content
    );
}

#[tokio::test]
async fn stale_go_symbol_location_does_not_return_a_sibling_function() {
    let ws = workspace();
    let source = write(
        &ws,
        "src/lib.go",
        "package sample\nfunc sibling() { target() }\nfunc target() {}\n",
    );
    commit(&ws);
    let symbol_path = source.clone();
    let def_path = source.clone();
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" => serde_json::json!([
            answers::symbol("target", 12, &symbol_path, 2, 24)
        ]),
        "textDocument/definition" => {
            let line = params
                .pointer("/position/line")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(1);
            if line == 1 {
                answers::locations(&def_path, &[(2, 23)])
            } else {
                answers::locations(&def_path, &[(3, 6)])
            }
        }
        "textDocument/documentSymbol" => serde_json::json!([
            {"name":"sibling","kind":12,"range":{"start":{"line":1,"character":0},"end":{"line":1,"character":32}},"selectionRange":{"start":{"line":1,"character":5},"end":{"line":1,"character":12}}},
            {"name":"target","kind":12,"range":{"start":{"line":2,"character":0},"end":{"line":2,"character":17}},"selectionRange":{"start":{"line":2,"character":5},"end":{"line":2,"character":11}}}
        ]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({ "symbol": "target" }),
    )
    .await
    .expect("the stale symbol location should be detected");
    let output = text_of(&result);
    assert!(output.contains("func target()"), "{output}");
    assert!(!output.contains("func sibling()"), "{output}");
}

#[tokio::test]
async fn qualified_rust_module_symbol_beats_same_named_python_method() {
    let ws = workspace();
    let rust = write(&ws, "src/commands.rs", "pub fn run() {}\n");
    let python = write(
        &ws,
        "scripts/live_walkthrough/record.py",
        "class Recorder:\n    def run(self):\n        return None\n",
    );
    commit(&ws);
    let rust_path = rust.clone();
    let python_path = python.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "workspace/symbol" => {
            let mut py = answers::symbol("run", 6, &python_path, 2, 9);
            py["containerName"] = serde_json::json!("Recorder");
            serde_json::json!([py, answers::symbol("run", 12, &rust_path, 1, 8)])
        }
        _ => serde_json::Value::Null,
    }))
    .await;
    let hit = prod_code_mcp::tools::resolve_symbol(remote, &ws.root(), "commands::run", None)
        .await
        .expect("the Rust module-qualified function resolves");
    assert_eq!(hit.path, rust);
    assert_eq!(hit.line, 1);
}

#[tokio::test]
async fn an_unknown_symbol_name_is_reported() {
    let ws = workspace();
    write(&ws, "src/lib.rs", "pub fn a() {}\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "workspace/symbol" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let err = execute_tool(
        remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({ "symbol": "does_not_exist" }),
    )
    .await
    .expect_err("nothing resolves");
    assert!(
        format!("{err:#}").contains("no symbol named `does_not_exist`"),
        "{err:#}"
    );
}

#[tokio::test]
async fn a_symbol_name_with_two_unrelated_hits_is_ambiguous() {
    let ws = workspace();
    let a = write(&ws, "src/a.rs", "pub fn record(x: i32) {}\n");
    let b = write(&ws, "src/b.rs", "pub fn record(y: &str) {}\n");
    let c = write(&ws, "src/c.rs", "pub fn record(z: bool) {}\n");
    let d = write(&ws, "src/d.rs", "pub fn record() {}\n");
    commit(&ws);

    // 1. Two tied candidates on a read-only navigation tool (<= 3 default) return both answers.
    let (a2, b2) = (a.clone(), b.clone());
    let remote_two = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" => serde_json::Value::Array(vec![
            answers::symbol("record", 12, &a2, 1, 8),
            answers::symbol("record", 12, &b2, 1, 8),
        ]),
        "textDocument/hover" => hover_naming_its_file(params),
        _ => serde_json::Value::Null,
    }))
    .await;
    let both = text_of(
        &execute_tool(
            remote_two,
            &ws.root(),
            "code_hover",
            serde_json::json!({ "symbol": "record" }),
        )
        .await
        .expect("two tied candidates are answered together on read-only navigation tools"),
    );
    assert!(both.contains("=== [1/2] [Function] record"), "{both}");
    assert!(both.contains("=== [2/2] [Function] record"), "{both}");
    assert!(both.contains("src/a.rs"), "{both}");
    assert!(both.contains("src/b.rs"), "{both}");

    // 2. Strict max_candidates=1 rejects two tied candidates and includes source signature snippets.
    let err_strict = execute_tool(
        remote_two,
        &ws.root(),
        "code_hover",
        serde_json::json!({ "symbol": "record", "max_candidates": 1 }),
    )
    .await
    .expect_err("max_candidates=1 rejects two tied hits");
    let strict_msg = format!("{err_strict:#}");
    assert!(strict_msg.contains("is ambiguous"), "{strict_msg}");
    assert!(strict_msg.contains("pub fn record(x: i32)"), "{strict_msg}");
    assert!(
        strict_msg.contains("pub fn record(y: &str)"),
        "{strict_msg}"
    );

    // 3. More than 3 tied unqualified candidates (> default limit 3) is rejected as ambiguous.
    let remote_four = scripted_gateway(Arc::new(move |method, _| match method {
        "workspace/symbol" => serde_json::Value::Array(vec![
            answers::symbol("record", 12, &a, 1, 8),
            answers::symbol("record", 12, &b, 1, 8),
            answers::symbol("record", 12, &c, 1, 8),
            answers::symbol("record", 12, &d, 1, 8),
        ]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let err = execute_tool(
        remote_four,
        &ws.root(),
        "code_hover",
        serde_json::json!({ "symbol": "record" }),
    )
    .await
    .expect_err("four unrelated hits exceed default max_candidates=3");
    assert!(
        format!("{err:#}").contains("is ambiguous (4 candidates)"),
        "{err:#}"
    );
}

#[tokio::test]
async fn qualified_symbol_with_field_and_method_or_overloads_returns_all_candidates() {
    let ws = workspace();
    let f = write(
        &ws,
        "src/lib.rs",
        "pub struct Config {\n    pub timeout: u64,\n}\nimpl Config {\n    pub fn timeout(&self) -> u64 { self.timeout }\n}\n",
    );
    commit(&ws);
    let f_clone = f.clone();
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" => {
            let mut field = answers::symbol("timeout", 8, &f_clone, 2, 9);
            field["containerName"] = serde_json::json!("Config");
            let mut method = answers::symbol("timeout", 6, &f_clone, 5, 12);
            method["containerName"] = serde_json::json!("Config");
            serde_json::Value::Array(vec![field, method])
        }
        "textDocument/hover" => {
            let line = params["position"]["line"].as_u64().unwrap_or_default();
            answers::hover(&format!("hover at line {}", line + 1))
        }
        _ => serde_json::Value::Null,
    }))
    .await;
    let out = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_hover",
            serde_json::json!({ "symbol": "Config::timeout", "max_candidates": 1 }),
        )
        .await
        .expect(
            "exact qualified name always returns both field and method even with max_candidates=1",
        ),
    );
    assert!(
        out.contains("=== [1/2] [Property] Config::timeout")
            || out.contains("=== [1/2] [Field] Config::timeout"),
        "{out}"
    );
    assert!(out.contains("=== [2/2] [Method] Config::timeout"), "{out}");
    assert!(out.contains("hover at line 2"), "{out}");
    assert!(out.contains("hover at line 5"), "{out}");
}

/// A hover answer that says which file it was asked in.
fn hover_naming_its_file(params: &serde_json::Value) -> serde_json::Value {
    let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
    answers::hover(&format!("asked in {uri}"))
}

/// A qualifier that is a module path picks the function whose file is that module (#324): a
/// free function has no container to match, so `a::record` used to be as ambiguous as `record`.
/// The crate's own name may lead the path.
#[tokio::test]
async fn a_module_path_qualifier_picks_the_function_in_that_modules_file() {
    let ws = workspace();
    write(
        &ws,
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    let a = write(&ws, "src/a.rs", "pub fn record() {}\n");
    let b = write(&ws, "src/b.rs", "pub fn record() {}\n");
    commit(&ws);
    let (a, b) = (a.clone(), b.clone());
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" => serde_json::Value::Array(vec![
            answers::symbol("record", 12, &a, 1, 8),
            answers::symbol("record", 12, &b, 1, 8),
        ]),
        "textDocument/hover" => hover_naming_its_file(params),
        _ => serde_json::Value::Null,
    }))
    .await;
    for symbol in [
        "a::record",
        "demo::a::record",
        "crate::a::record",
        "b::record",
    ] {
        let text = text_of(
            &execute_tool(
                remote,
                &ws.root(),
                "code_hover",
                serde_json::json!({ "symbol": symbol }),
            )
            .await
            .unwrap_or_else(|err| panic!("{symbol}: {err:#}")),
        );
        let file = if symbol.starts_with("b::") {
            "src/b.rs"
        } else {
            "src/a.rs"
        };
        assert!(text.contains(file), "{symbol}: {text}");
    }
    let error = prod_code_mcp::tools::resolve_symbol(remote, &ws.root(), "bogus::a::record", None)
        .await
        .expect_err("an arbitrary leading segment is not a crate name");
    assert!(
        format!("{error:#}").contains("no symbol named `bogus::a::record`"),
        "{error:#}"
    );
}

/// A bare name is the type's, not the variant of an enum that carries it (#325):
/// `Handshake` is the struct, `Message::Handshake` the variant.
#[tokio::test]
async fn a_bare_name_is_the_type_and_the_enum_qualifies_its_variant() {
    let ws = workspace();
    let messages = write(
        &ws,
        "src/messages.rs",
        "pub enum Message {\n    Handshake(Handshake),\n}\n\npub struct Handshake;\n",
    );
    commit(&ws);
    let path = messages.clone();
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" => {
            let mut variant = answers::symbol("Handshake", 22, &path, 2, 5);
            variant["containerName"] = serde_json::json!("Message");
            serde_json::Value::Array(vec![
                variant,
                answers::symbol("Handshake", 23, &path, 5, 12),
            ])
        }
        "textDocument/hover" => {
            let line = params["position"]["line"].as_u64().unwrap_or_default();
            answers::hover(&format!("asked at line {}", line + 1))
        }
        _ => serde_json::Value::Null,
    }))
    .await;
    for (symbol, line) in [("Handshake", 5), ("Message::Handshake", 2)] {
        let text = text_of(
            &execute_tool(
                remote,
                &ws.root(),
                "code_hover",
                serde_json::json!({ "symbol": symbol }),
            )
            .await
            .unwrap_or_else(|err| panic!("{symbol}: {err:#}")),
        );
        assert!(
            text.contains(&format!("asked at line {line}")),
            "{symbol}: {text}"
        );
    }
}

/// A name the root project's server does not know is looked for in the checkout's nested
/// projects of other languages (#318): a Swift class next to a Go module is in no index gopls
/// keeps. The first searches are the Go module's (the second a retry for a loading index), and
/// the Swift file's project answers after them.
#[tokio::test]
async fn a_name_only_a_nested_project_declares_is_found_there() {
    let ws = Workspace::new(&[
        ("go.mod", "module example.com/app\n\ngo 1.22\n"),
        ("main.go", "package main\n\nfunc main() {}\n"),
        (
            "ios/Widget.swift",
            "public final class NestedWidget {\n    public init() {}\n}\n",
        ),
    ]);
    let swift = ws.path("ios/Widget.swift");
    let searches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&searches);
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" => {
            if counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 2 {
                serde_json::json!([])
            } else {
                serde_json::json!([answers::symbol("NestedWidget", 5, &swift, 1, 20)])
            }
        }
        "textDocument/hover" => hover_naming_its_file(params),
        _ => serde_json::Value::Null,
    }))
    .await;
    let text = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_hover",
            serde_json::json!({ "symbol": "NestedWidget" }),
        )
        .await
        .expect("the Swift class resolves"),
    );
    assert!(text.contains("ios/Widget.swift"), "{text}");
    assert!(
        searches.load(std::sync::atomic::Ordering::SeqCst) >= 3,
        "the nested project was asked"
    );
}

/// sourcekit-lsp keeps no index for Swift files a package does not build, and answers
/// `workspace/symbol` with nothing: the outline of the nested project's files that name the
/// symbol finds the declaration instead (#318).
#[tokio::test]
async fn a_nested_project_without_an_index_is_searched_through_its_outlines() {
    let ws = Workspace::new(&[
        ("go.mod", "module example.com/app\n\ngo 1.22\n"),
        ("main.go", "package main\n\nfunc main() {}\n"),
        ("ios/Other.swift", "public struct Other {}\n"),
        (
            "ios/Widget.swift",
            "public final class NestedWidget {\n    public init() {}\n}\n",
        ),
    ]);
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" => serde_json::json!([]),
        "textDocument/documentSymbol" => {
            let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
            assert!(
                uri.ends_with("ios/Widget.swift"),
                "only the file that names the symbol is outlined: {uri}"
            );
            serde_json::json!([{
                "name": "NestedWidget",
                "kind": 5,
                "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 2, "character": 1 } },
                "selectionRange": { "start": { "line": 0, "character": 19 }, "end": { "line": 0, "character": 31 } },
                "children": []
            }])
        }
        "textDocument/hover" => hover_naming_its_file(params),
        _ => serde_json::Value::Null,
    }))
    .await;
    let text = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_hover",
            serde_json::json!({ "symbol": "NestedWidget" }),
        )
        .await
        .expect("the Swift class resolves through the outline"),
    );
    assert!(text.contains("ios/Widget.swift"), "{text}");
}

/// A range on the lines `from` to `to`, for a scripted outline.
fn lines(from: u32, to: u32) -> serde_json::Value {
    serde_json::json!({
        "start": { "line": from, "character": 0 },
        "end": { "line": to, "character": 1 }
    })
}

/// A Swift package declaring `DeclaredThing`, and a gateway whose `workspace/symbol` knows
/// nothing (sourcekit-lsp before a build) while the package file's outline names it.
async fn a_swift_package_without_an_index(
    package: &str,
    extra: &[(String, String)],
) -> (Workspace, std::net::SocketAddr) {
    let mut files: Vec<(String, String)> = vec![
        (
            "go.mod".into(),
            "module example.com/app\n\ngo 1.22\n".into(),
        ),
        ("main.go".into(), "package main\n\nfunc main() {}\n".into()),
        (
            format!("{package}/Package.swift"),
            "// swift-tools-version:5.9\n".into(),
        ),
        (
            format!("{package}/Sources/Pkg/Thing.swift"),
            "public struct DeclaredThing {}\n".into(),
        ),
    ];
    files.extend(extra.iter().cloned());
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let ws = Workspace::new(&refs);
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" => serde_json::json!([]),
        "textDocument/documentSymbol" => {
            let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
            if uri.ends_with("Sources/Pkg/Thing.swift") {
                serde_json::json!([{
                    "name": "DeclaredThing",
                    "kind": 23,
                    "range": lines(0, 0),
                    "selectionRange": { "start": { "line": 0, "character": 14 }, "end": { "line": 0, "character": 27 } },
                    "children": []
                }])
            } else {
                serde_json::json!([])
            }
        }
        "textDocument/hover" => hover_naming_its_file(params),
        _ => serde_json::Value::Null,
    }))
    .await;
    (ws, remote)
}

/// A name only a nested package declares is found there even when more projects than a search
/// asks come before it: the projects whose sources name it are asked first (#358). The walk that
/// took the first six projects it met spent them on directories of loose scripts.
#[tokio::test]
async fn the_nested_project_that_names_the_symbol_is_asked_before_the_others() {
    let scripts: Vec<(String, String)> = (0..8)
        .map(|i| {
            (
                format!("ztools/t{i}/run.py"),
                "print('hello')\n".to_string(),
            )
        })
        .collect();
    let (ws, remote) = a_swift_package_without_an_index("apkg", &scripts).await;
    let text = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_hover",
            serde_json::json!({ "symbol": "DeclaredThing" }),
        )
        .await
        .expect("the Swift struct resolves past the scripts"),
    );
    assert!(text.contains("apkg/Sources/Pkg/Thing.swift"), "{text}");
}

/// When candidate projects naming the symbol exist, symbol lookup does not query unrelated
/// projects and prioritizes declaring files in documentSymbol outlines (#767).
#[tokio::test]
async fn candidate_nested_project_fast_path_avoids_unrelated_projects_and_outlines() {
    let ws = Workspace::new(&[
        ("go.mod", "module example.com/app\n\ngo 1.22\n"),
        ("main.go", "package main\n\nfunc main() {}\n"),
        ("swift/Package.swift", "// swift-tools-version:5.9\n"),
        (
            "swift/Sources/Caller.swift",
            "func call() { DeclaredThing() }\n",
        ),
        (
            "swift/Sources/Thing.swift",
            "public struct DeclaredThing {}\n",
        ),
        ("unrelated/Package.swift", "// swift-tools-version:5.9\n"),
        (
            "unrelated/Sources/Other.swift",
            "public struct OtherThing {}\n",
        ),
    ]);
    let outlines = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let outlines_clone = Arc::clone(&outlines);
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" => serde_json::json!([]),
        "textDocument/documentSymbol" => {
            let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
            assert!(
                !uri.contains("unrelated"),
                "unrelated nested project must never be queried: {uri}"
            );
            assert!(
                uri.ends_with("Thing.swift"),
                "declaration file must be outlined first: {uri}"
            );
            outlines_clone.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            serde_json::json!([{
                "name": "DeclaredThing",
                "kind": 23,
                "range": lines(0, 0),
                "selectionRange": { "start": { "line": 0, "character": 14 }, "end": { "line": 0, "character": 27 } },
                "children": []
            }])
        }
        "textDocument/hover" => hover_naming_its_file(params),
        _ => serde_json::Value::Null,
    }))
    .await;
    let text = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_hover",
            serde_json::json!({ "symbol": "DeclaredThing" }),
        )
        .await
        .expect("the Swift struct resolves"),
    );
    assert!(text.contains("swift/Sources/Thing.swift"), "{text}");
    assert_eq!(
        outlines.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "only the declaring file was outlined"
    );
}

#[tokio::test]
async fn qualified_swift_symbol_uses_nested_engine_when_root_engine_is_unavailable() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"mixed\"\nversion = \"0.1.0\"\n",
        ),
        ("src/lib.rs", "pub fn root() {}\n"),
        ("swift/Package.swift", "// swift-tools-version: 5.9\n"),
        (
            "swift/Sources/App/ExampleController.swift",
            "public struct ExampleController {\n    public func newItem() {}\n}\n",
        ),
    ]);
    let swift_path = ws.root().join("swift/Sources/App/ExampleController.swift");
    let definition_path = swift_path.clone();
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "prod-code/handshake"
            if params
                .get("preferred_engine")
                .and_then(serde_json::Value::as_str)
                == Some("rust") =>
        {
            serde_json::json!({"refuse_handshake":"no reachable gateway serves rust"})
        }
        "workspace/symbol" => {
            serde_json::json!([answers::symbol("ExampleController.newItem", 6, &swift_path, 2, 21)])
        }
        "textDocument/definition" => answers::locations(&definition_path, &[(2, 17)]),
        "textDocument/documentSymbol" => serde_json::json!([
            {"name":"ExampleController","kind":23,"range":{"start":{"line":0,"character":0},"end":{"line":2,"character":1}},"selectionRange":{"start":{"line":0,"character":14},"end":{"line":0,"character":32}},"children":[
                {"name":"newItem","kind":6,"range":{"start":{"line":1,"character":4},"end":{"line":1,"character":28}},"selectionRange":{"start":{"line":1,"character":18},"end":{"line":1,"character":25}}}
            ]}
        ]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({ "symbol": "ExampleController.newItem" }),
    )
    .await
    .expect("the Swift nested project should resolve without the root Rust backend");
    let text = text_of(&result);
    assert!(text.contains("ExampleController.swift"), "{text}");
    assert!(text.contains("newItem"), "{text}");
}

/// Five functions per Go file, `<Stem>1` to `<Stem>5`, as a server outlines them.
fn five_functions(params: &serde_json::Value) -> serde_json::Value {
    let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
    let stem = uri
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .trim_end_matches(".go")
        .to_ascii_uppercase();
    serde_json::Value::Array(
        (1..=5)
            .map(|i| answers::document_symbol(&format!("Func{stem}{i}"), 12, i, i, 6))
            .collect(),
    )
}

/// A directory's outline stops at its byte budget and names the files it did not reach, with
/// exact counts; a first file over the budget alone is cut after the symbols that fit (#368).
#[tokio::test]
async fn a_directory_outline_stops_at_its_budget_and_says_what_it_left_out() {
    let ws = Workspace::new(&[
        ("go.mod", "module example.com/app\n\ngo 1.22\n"),
        ("pkg/a.go", "package pkg\n"),
        ("pkg/b.go", "package pkg\n"),
        ("pkg/c.go", "package pkg\n"),
    ]);
    let remote = scripted_gateway(Arc::new(|method, params| match method {
        "textDocument/documentSymbol" => five_functions(params),
        _ => serde_json::Value::Null,
    }))
    .await;
    let root = ws.root();
    let outline = |args: serde_json::Value| execute_tool(remote, &root, "code_outline", args);

    let whole = text_of(
        &outline(serde_json::json!({ "path": "pkg" }))
            .await
            .expect("outline"),
    );
    assert!(
        whole.contains("3 file(s) outlined, 0 skipped, 15 symbol(s) listed"),
        "{whole}"
    );
    assert!(!whole.contains("stops"), "{whole}");

    let budgeted = text_of(
        &outline(serde_json::json!({ "path": "pkg", "max_bytes": 400 }))
            .await
            .expect("outline"),
    );
    assert!(
        budgeted.contains("FuncA5") && budgeted.contains("FuncB5"),
        "{budgeted}"
    );
    assert!(!budgeted.contains("FuncC1"), "{budgeted}");
    assert!(
        budgeted.contains("2 file(s) outlined, 0 skipped, 10 symbol(s) listed"),
        "{budgeted}"
    );
    assert!(
        budgeted.contains(
            "The listing stops at the budget of 400 bytes; 1 more file(s) not outlined: c.go."
        ),
        "{budgeted}"
    );

    let first_only = text_of(
        &outline(serde_json::json!({ "path": "pkg", "max_items": 3 }))
            .await
            .expect("outline"),
    );
    assert!(
        first_only.contains("FuncA3") && !first_only.contains("FuncA4"),
        "{first_only}"
    );
    assert!(
        first_only.contains("2 more symbol(s) of this file not listed"),
        "{first_only}"
    );
    assert!(
        first_only.contains(
            "The listing stops at the limit of 3 symbols; 2 more file(s) not outlined: b.go, c.go."
        ),
        "{first_only}"
    );
}

/// `kinds` and `exported_only` narrow an outline; Go exports capitalised names, and a method only
/// when its receiver's type is exported too (#368).
#[tokio::test]
async fn an_outline_lists_the_kinds_and_exports_asked_for() {
    let ws = Workspace::new(&[
        ("go.mod", "module example.com/app\n\ngo 1.22\n"),
        (
            "pkg/x.go",
            "package pkg\nfunc Exported() {}\nfunc hidden() {}\ntype Thing struct{}\nfunc (t *Thing) Run() {}\nfunc (t *thing) Run() {}\n",
        ),
    ]);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/documentSymbol" => serde_json::json!([
            answers::document_symbol("Exported", 12, 2, 2, 6),
            answers::document_symbol("hidden", 12, 3, 3, 6),
            answers::document_symbol("Thing", 23, 4, 4, 6),
            answers::document_symbol("(*Thing).Run", 6, 5, 5, 18),
            answers::document_symbol("(*thing).Run", 6, 6, 6, 18),
        ]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let root = ws.root();
    let outline = |args: serde_json::Value| execute_tool(remote, &root, "code_outline", args);

    let exported = text_of(
        &outline(serde_json::json!({ "path": "pkg/x.go", "exported_only": true }))
            .await
            .expect("outline"),
    );
    for name in ["Exported", "[Struct] Thing", "(*Thing).Run"] {
        assert!(exported.contains(name), "{name}: {exported}");
    }
    assert!(
        !exported.contains("hidden") && !exported.contains("(*thing).Run"),
        "{exported}"
    );

    let functions = text_of(
        &outline(serde_json::json!({ "path": "pkg/x.go", "kinds": ["Function"] }))
            .await
            .expect("outline"),
    );
    assert!(
        functions.contains("Exported") && functions.contains("hidden"),
        "{functions}"
    );
    assert!(!functions.contains("Thing"), "{functions}");
}

/// A package's exports leave its test files out: Go's `TestX` is capitalised, but no part of the
/// package's API (#368).
#[tokio::test]
async fn a_directory_outline_of_exports_leaves_the_tests_out() {
    let ws = Workspace::new(&[
        ("go.mod", "module example.com/app\n\ngo 1.22\n"),
        ("pkg/x.go", "package pkg\n"),
        ("pkg/x_test.go", "package pkg\n"),
    ]);
    let remote = scripted_gateway(Arc::new(|method, params| match method {
        "textDocument/documentSymbol" => five_functions(params),
        _ => serde_json::Value::Null,
    }))
    .await;
    let text = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_outline",
            serde_json::json!({ "path": "pkg", "exported_only": true }),
        )
        .await
        .expect("outline"),
    );
    assert!(
        text.contains("pkg/x.go") && !text.contains("x_test.go"),
        "{text}"
    );
    assert!(
        text.contains("1 file(s) outlined, 0 skipped, 5 symbol(s) listed, 1 test file(s) left out"),
        "{text}"
    );
}

/// Rust exports what its declaration marks `pub`, read from the file's text (#368).
#[tokio::test]
async fn a_rust_outline_of_exports_lists_the_pub_items() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
        ),
        (
            "src/lib.rs",
            "pub fn open() {}\nfn closed() {}\npub(crate) fn inner() {}\n",
        ),
    ]);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/documentSymbol" => serde_json::json!([
            answers::document_symbol("open", 12, 1, 1, 8),
            answers::document_symbol("closed", 12, 2, 2, 4),
            answers::document_symbol("inner", 12, 3, 3, 15),
        ]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let text = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_outline",
            serde_json::json!({ "path": "src/lib.rs", "exported_only": true }),
        )
        .await
        .expect("outline"),
    );
    assert!(text.contains("open") && text.contains("inner"), "{text}");
    assert!(!text.contains("closed"), "{text}");
}

/// A directory with no source files of its own names its subdirectories that have some (#368):
/// it said "0 file(s) outlined" for a Go module's `internal/`.
#[tokio::test]
async fn a_directory_of_packages_names_its_subdirectories() {
    let ws = Workspace::new(&[
        ("go.mod", "module example.com/app\n\ngo 1.22\n"),
        ("internal/alpha/a.go", "package alpha\n"),
        ("internal/alpha/b.go", "package alpha\n"),
        ("internal/beta/c.go", "package beta\n"),
        ("internal/docs/README.md", "# docs\n"),
    ]);
    let remote = scripted_gateway(Arc::new(|_, _| serde_json::Value::Null)).await;
    let text = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_outline",
            serde_json::json!({ "path": "internal" }),
        )
        .await
        .expect("outline"),
    );
    assert!(
        text.contains("internal has no source files of its own; outline one of its 2 subdirectories with sources:"),
        "{text}"
    );
    assert!(text.contains("internal/alpha (2 source file(s))"), "{text}");
    assert!(text.contains("internal/beta (1 source file(s))"), "{text}");
    assert!(!text.contains("docs"), "{text}");
}

/// A Markdown file's outline is its headings, read without a server (#362): front matter and
/// fenced code are not headings.
#[tokio::test]
async fn a_markdown_outline_lists_its_headings() {
    let ws = Workspace::new(&[(
        "docs/guide.md",
        "---\ntitle: x\n# not a heading\n---\n# Guide\n\n## Install ##\n\n```sh\n# not a heading either\n```\n\n### Linux\n#hashtag\n",
    )]);
    let remote = scripted_gateway(Arc::new(|_, _| serde_json::Value::Null)).await;
    let root = ws.root();
    let outline = |depth: u64| {
        execute_tool(
            remote,
            &root,
            "code_outline",
            serde_json::json!({ "path": "docs/guide.md", "max_depth": depth }),
        )
    };
    let text = text_of(&outline(3).await.expect("the outline"));
    assert!(text.contains("[Heading 1] Guide (line 5)"), "{text}");
    assert!(text.contains("[Heading 2] Install (line 7)"), "{text}");
    assert!(text.contains("[Heading 3] Linux (line 13)"), "{text}");
    assert!(
        !text.contains("not a heading") && !text.contains("hashtag"),
        "{text}"
    );
    let shallow = text_of(&outline(1).await.expect("the outline"));
    assert!(
        shallow.contains("Guide") && !shallow.contains("Install"),
        "{shallow}"
    );
}

/// A file no language server serves gets an error that says so, not the empty answer the
/// checkout's server gives for it (#362).
#[tokio::test]
async fn an_outline_of_a_file_no_server_serves_says_so() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
        ),
        ("scripts/build.zig", "pub fn main() void {}\n"),
    ]);
    let remote = scripted_gateway(Arc::new(|_, _| serde_json::Value::Null)).await;
    let text = match execute_tool(
        remote,
        &ws.root(),
        "code_outline",
        serde_json::json!({ "path": "scripts/build.zig" }),
    )
    .await
    {
        Ok(result) => text_of(&result),
        Err(err) => format!("{err:#}"),
    };
    assert!(
        text.contains("no language server serves `.zig` files"),
        "{text}"
    );
    assert!(text.contains("language not supported"), "{text}");
}

/// A shell script's outline is read from the file, listing its functions, with no gateway
/// answer needed (#1851).
#[tokio::test]
async fn a_shell_script_is_outlined_from_its_functions() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
        ),
        (
            "scripts/run.sh",
            "#!/bin/bash\nset -e\nsetup() {\n  :\n}\nfunction run_all {\n  setup\n}\n",
        ),
    ]);
    let remote = scripted_gateway(Arc::new(|_, _| serde_json::Value::Null)).await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_outline",
        serde_json::json!({ "path": "scripts/run.sh" }),
    )
    .await
    .expect("a shell outline");
    let text = text_of(&result);
    assert!(text.contains("[Function] setup (line 3)"), "{text}");
    assert!(text.contains("[Function] run_all (line 6)"), "{text}");
}

/// No language server serves assembly, so its outline is read from the file: global symbols,
/// labels and macros, without asking a gateway anything (#1935).
#[tokio::test]
async fn an_assembly_file_is_outlined_from_its_labels() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
        ),
        (
            "boot/entry.S",
            ".globl _start\n_start:\n  b main\n.Ltmp:\nmain:\n  ret\n",
        ),
    ]);
    let remote = scripted_gateway(Arc::new(|_, _| serde_json::Value::Null)).await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_outline",
        serde_json::json!({ "path": "boot/entry.S" }),
    )
    .await
    .expect("an assembly outline");
    let text = text_of(&result);
    assert!(text.contains("[Global] _start (line 1)"), "{text}");
    assert!(text.contains("[Label] main (line 5)"), "{text}");
    assert!(!text.contains(".Ltmp"), "{text}");
}

/// A Markdown file with CRLF line endings and TOML front-matter parses headings correctly.
#[tokio::test]
async fn a_markdown_outline_supports_crlf_and_toml_front_matter() {
    let ws = Workspace::new(&[(
        "docs/toml.md",
        "+++\r\ntitle = \"Test\"\r\n# not heading\r\n+++\r\n# Intro\r\n\r\n## Details\r\n",
    )]);
    let remote = scripted_gateway(Arc::new(|_, _| serde_json::Value::Null)).await;
    let root = ws.root();
    let text = text_of(
        &execute_tool(
            remote,
            &root,
            "code_outline",
            serde_json::json!({ "path": "docs/toml.md" }),
        )
        .await
        .expect("outline"),
    );
    assert!(text.contains("[Heading 1] Intro"), "{text}");
    assert!(text.contains("[Heading 2] Details"), "{text}");
    assert!(!text.contains("not heading"), "{text}");
}

/// A Protobuf file outlines its package, services, methods, messages, fields, and enum members.
#[tokio::test]
async fn a_protobuf_outline_lists_declarations_with_depth_and_kinds() {
    let proto_src = r#"syntax = "proto3";

// Service package
package acme.greeter.v1;

/* Multi-line
   service comment */
service GreeterService {
    rpc SayHello (HelloRequest) returns (HelloResponse);
    rpc StreamHello (stream HelloRequest) returns (stream HelloResponse) {}
}

message HelloRequest {
    string name = 1;
    int32 count = 2;

    enum Mood {
        MOOD_UNSPECIFIED = 0;
        MOOD_HAPPY = 1;
    }

    Mood mood = 3;
}
"#;
    let ws = Workspace::new(&[("proto/greeter.proto", proto_src)]);
    let remote = scripted_gateway(Arc::new(|_, _| serde_json::Value::Null)).await;
    let root = ws.root();

    let full = text_of(
        &execute_tool(
            remote,
            &root,
            "code_outline",
            serde_json::json!({ "path": "proto/greeter.proto", "max_depth": 3 }),
        )
        .await
        .expect("full proto outline"),
    );

    assert!(
        full.contains("[Package] acme.greeter.v1 (line 4)"),
        "{full}"
    );
    assert!(full.contains("[Service] GreeterService (line 8)"), "{full}");
    assert!(full.contains("[Method] SayHello (line 9)"), "{full}");
    assert!(full.contains("[Method] StreamHello (line 10)"), "{full}");
    assert!(full.contains("[Message] HelloRequest (line 13)"), "{full}");
    assert!(full.contains("[Field] name (line 14)"), "{full}");
    assert!(full.contains("[Field] count (line 15)"), "{full}");
    assert!(full.contains("[Enum] Mood (line 17)"), "{full}");
    assert!(
        full.contains("[EnumMember] MOOD_UNSPECIFIED (line 18)"),
        "{full}"
    );
    assert!(full.contains("[EnumMember] MOOD_HAPPY (line 19)"), "{full}");
    assert!(full.contains("[Field] mood (line 22)"), "{full}");

    // Shallow depth (max_depth: 1) only lists top-level items
    let shallow = text_of(
        &execute_tool(
            remote,
            &root,
            "code_outline",
            serde_json::json!({ "path": "proto/greeter.proto", "max_depth": 1 }),
        )
        .await
        .expect("shallow proto outline"),
    );
    assert!(shallow.contains("[Package] acme.greeter.v1"), "{shallow}");
    assert!(shallow.contains("[Service] GreeterService"), "{shallow}");
    assert!(shallow.contains("[Message] HelloRequest"), "{shallow}");
    assert!(!shallow.contains("[Method]"), "{shallow}");
    assert!(!shallow.contains("[Field]"), "{shallow}");

    // Kinds filter
    let services_only = text_of(
        &execute_tool(
            remote,
            &root,
            "code_outline",
            serde_json::json!({ "path": "proto/greeter.proto", "kinds": ["service"] }),
        )
        .await
        .expect("service only proto outline"),
    );
    assert!(
        services_only.contains("[Service] GreeterService"),
        "{services_only}"
    );
    assert!(!services_only.contains("[Message]"), "{services_only}");
}

/// A position on no name is an error that shows the line, not "No references found" (#373).
#[tokio::test]
async fn references_at_a_position_on_no_name_say_so() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
        ),
        ("src/lib.rs", "#[inline]\npub fn a() {}\n"),
    ]);
    let remote = scripted_gateway(Arc::new(|_, _| serde_json::json!([]))).await;
    let text = match execute_tool(
        remote,
        &ws.root(),
        "code_references",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 1 }),
    )
    .await
    {
        Ok(result) => text_of(&result),
        Err(err) => format!("{err:#}"),
    };
    assert!(
        text.contains("src/lib.rs:1:1 is on no name; the line reads `#[inline]`"),
        "{text}"
    );

    // On the attribute's name, one line above the function: nothing uses it, and the answer
    // says what the position was on.
    let text = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_references",
            serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 3 }),
        )
        .await
        .expect("the references"),
    );
    assert!(
        text.contains(
            "No references found.\n(the position is on `inline`; the line reads `#[inline]`)"
        ),
        "{text}"
    );
}

/// A dependency's type asked about at its declaration, where `symbol` lands, has its uses in the
/// checkout as references: the server found none from inside the dependency's file, so they are
/// asked from a use whose definition is that declaration (#373).
#[tokio::test]
async fn a_dependencys_type_asked_at_its_declaration_has_the_checkouts_uses() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
        ),
        (
            "src/main.rs",
            "use dep::Widget;\n\nfn main() {\n    let _w = Widget;\n}\n",
        ),
    ]);
    let declaration = "/srv/registry/dep/src/lib.rs";
    let main = ws.path("src/main.rs");
    let remote = scripted_gateway(Arc::new(move |method, params| {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
        match method {
            "prod-code/readFile" => serde_json::json!("pub struct Widget;\n"),
            "textDocument/definition" if uri.ends_with("src/main.rs") => serde_json::json!([{
                "uri": format!("file://{declaration}"),
                "range": { "start": { "line": 0, "character": 11 }, "end": { "line": 0, "character": 17 } }
            }]),
            "textDocument/references" if uri.ends_with("src/main.rs") => {
                answers::locations(&main, &[(1, 10), (4, 14)])
            }
            "textDocument/references" => serde_json::json!([]),
            _ => serde_json::Value::Null,
        }
    }))
    .await;
    let text = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_references",
            serde_json::json!({ "path": declaration, "line": 1, "character": 12 }),
        )
        .await
        .expect("the references"),
    );
    assert!(
        text.contains("asked from a use of `Widget` in the checkout, src/main.rs:1:10"),
        "{text}"
    );
    assert!(text.contains("Found 2 reference(s)"), "{text}");
}

/// A file no target compiles, walked before the real use and naming the type more often than the
/// whole budget of questions, costs two of them, not all (#373).
#[tokio::test]
async fn a_file_no_target_compiles_does_not_spend_the_search_for_a_use() {
    let orphan = "use dep::Widget;\n".repeat(50);
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
        ),
        ("src/a_orphan.rs", &orphan),
        (
            "src/main.rs",
            "use dep::Widget;\n\nfn main() {\n    let _w = Widget;\n}\n",
        ),
    ]);
    let declaration = "/srv/registry/dep/src/lib.rs";
    let main = ws.path("src/main.rs");
    let remote = scripted_gateway(Arc::new(move |method, params| {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
        match method {
            "prod-code/readFile" => serde_json::json!("pub struct Widget;\n"),
            "textDocument/definition" if uri.ends_with("src/main.rs") => serde_json::json!([{
                "uri": format!("file://{declaration}"),
                "range": { "start": { "line": 0, "character": 11 }, "end": { "line": 0, "character": 17 } }
            }]),
            "textDocument/references" if uri.ends_with("src/main.rs") => {
                answers::locations(&main, &[(1, 10), (4, 14)])
            }
            "textDocument/references" => serde_json::json!([]),
            _ => serde_json::Value::Null,
        }
    }))
    .await;
    let text = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_references",
            serde_json::json!({ "path": declaration, "line": 1, "character": 12 }),
        )
        .await
        .expect("the references"),
    );
    assert!(
        text.contains("asked from a use of `Widget` in the checkout, src/main.rs:1:10"),
        "{text}"
    );
    assert!(text.contains("Found 2 reference(s)"), "{text}");
}

/// An empty `workspace/symbol` from a warm engine is the answer. An engine loaded moments ago is
/// asked again until it has indexed, and a gateway that does not say when it loaded its engine
/// gets one retry: a miss used to pay an 800 ms pause in every project it asked (#381).
#[tokio::test]
async fn an_empty_symbol_search_is_asked_again_only_of_an_engine_still_loading() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    // The engine's age, whether the gateway holds index questions until the server is ready
    // (#391), whether its first answer takes a second, the search from which the index has the
    // symbol, the searches asked and whether the symbol is found. An engine 29.5 s old whose
    // first answer takes a second is young when asked, however old when it answers; a gated
    // engine's empty answer is final however young it is.
    let cases = [
        (Some(3_600_000u64), false, false, usize::MAX, 1usize, false),
        (Some(0), false, false, 3, 3, true),
        (Some(29_500), false, true, 2, 2, true),
        (None, false, false, usize::MAX, 2, false),
        (Some(0), true, false, usize::MAX, 1, false),
    ];
    for (age, gated, slow_first, indexed_from, searches, found) in cases {
        let ws = Workspace::new(&[
            (
                "Cargo.toml",
                "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
            ),
            ("src/lib.rs", "pub fn a() {}\n"),
        ]);
        let lib = ws.path("src/lib.rs");
        let asked = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&asked);
        let remote = scripted_gateway(Arc::new(move |method, _| match method {
            "prod-code/handshake" => age.map_or(
                serde_json::Value::Null,
                |ms| serde_json::json!({ "engine_age_ms": ms, "index_gated": gated }),
            ),
            "workspace/symbol" => {
                let search = counted.fetch_add(1, Ordering::Relaxed) + 1;
                if slow_first && search == 1 {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
                if search >= indexed_from {
                    serde_json::json!([answers::symbol("missing", 12, &lib, 1, 8)])
                } else {
                    serde_json::json!([])
                }
            }
            _ => serde_json::Value::Null,
        }))
        .await;
        let text = text_of(
            &execute_tool(
                remote,
                &ws.root(),
                "code_symbols",
                serde_json::json!({ "query": "missing" }),
            )
            .await
            .expect("the search"),
        );
        assert_eq!(
            text.contains("[Function] missing"),
            found,
            "engine loaded {age:?} ms ago: {text}"
        );
        assert_eq!(
            asked.load(Ordering::Relaxed),
            searches,
            "engine loaded {age:?} ms ago"
        );
    }
}

/// A request from the server that reaches the client with the id of its question is not taken
/// for the answer: gopls's `workspace/configuration`, passed on with id 2, answered a
/// `workspace/symbol` with nothing (#391).
#[tokio::test]
async fn a_server_request_with_the_questions_id_is_not_its_answer() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
        ),
        ("src/lib.rs", "pub fn a() {}\n"),
    ]);
    let lib = ws.path("src/lib.rs");
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "prod-code/server-request" => serde_json::json!({
            "jsonrpc": "2.0", "method": "workspace/configuration", "params": { "items": [{ "section": "gopls" }] }
        }),
        "textDocument/references" => answers::locations(&lib, &[(1, 8)]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let text = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_references",
            serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
        )
        .await
        .expect("the references"),
    );
    assert!(text.contains("Found 1 reference(s)"), "{text}");
}

/// An answer the server gave while still indexing says so under the answer, instead of passing
/// for the whole answer (#391).
#[tokio::test]
async fn an_answer_given_while_the_server_indexes_says_so() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
        ),
        ("src/lib.rs", "pub fn a() {}\n"),
    ]);
    let lib = ws.path("src/lib.rs");
    let found = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "prod-code/busy" => serde_json::json!({
            "title": "indexing", "message": "1234/5000", "percentage": 25, "for_ms": 3200
        }),
        "textDocument/references" => answers::locations(&found, &[(1, 8)]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let text = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_references",
            serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
        )
        .await
        .expect("the references"),
    );
    assert!(text.contains("Found 1 reference(s)"), "{text}");
    // 25% in 3.2 s: about 10 s still to go.
    assert!(
        text.contains("(the language server was still indexing (1234/5000, 25%) for 3 s when asked: this answer may be incomplete, and an empty list is not final. Ask again in about 10 s.)"),
        "{text}"
    );

    // An empty list given while indexing is not left to pass for the answer: the same note.
    let empty = scripted_gateway(Arc::new(move |method, _| match method {
        "prod-code/busy" => serde_json::json!({ "title": "indexing", "for_ms": 1000 }),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        empty,
        &ws.root(),
        "code_references",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
    )
    .await
    .expect("the references");
    let text = text_of(&result);
    assert!(
        text.contains("an empty list is not final. Ask again in about 30 s."),
        "{text}"
    );
    let structured = result.structured_content.expect("structured content");
    assert_eq!(structured["answer_final"], false);
    assert_eq!(structured["retry_after_secs"], 30);

    // The next answer, given by a ready server, carries no note left over from this one.
    let ready = scripted_gateway(Arc::new(move |method, _| match method {
        "textDocument/references" => answers::locations(&lib, &[(1, 8)]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let text = text_of(
        &execute_tool(
            ready,
            &ws.root(),
            "code_references",
            serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
        )
        .await
        .expect("the references"),
    );
    assert!(!text.contains("still"), "{text}");
}

/// A server that should say when it has indexed and says nothing, and answers with an empty list:
/// the answer says that the list is not proven final, without a time to come back at, since there
/// is no work to wait for (#1969).
#[tokio::test]
async fn an_empty_answer_from_a_server_that_does_not_report_is_not_proven_final() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
        ),
        ("src/lib.rs", "pub fn a() {}\n"),
    ]);
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "prod-code/busy" => serde_json::json!({
            "title": "not reporting", "unreported": true, "for_ms": 4000
        }),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_references",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
    )
    .await
    .expect("the references");
    let text = text_of(&result);
    assert!(
        text.contains(
            "does not say whether it is still indexing, so an empty list is not proven final"
        ),
        "{text}"
    );
    assert!(
        !text.contains("Ask again"),
        "no time to come back at: {text}"
    );
    let structured = result.structured_content.expect("structured content");
    assert_eq!(structured["answer_final"], false);
    assert!(structured.get("retry_after_secs").is_none(), "{structured}");
}

/// A name the index lacks but a source file declares is answered with that declaration and why
/// the analyzer has nothing there: no hover at it means a file no target loads; a hover means an
/// item the index does not list. A name declared nowhere keeps the plain answer (#379).
#[tokio::test]
async fn a_name_declared_in_a_file_the_analyzer_does_not_load_says_where() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
        ),
        ("src/lib.rs", "pub fn a() {\n    fn inner_helper() {}\n}\n"),
        (
            "src/orphan.rs",
            "use crate::a;\n\npub struct Lost {\n    pub at: u64,\n}\n\npub struct Duplicate {\n    pub first: u32,\n}\n",
        ),
        (
            "src/orphan_two.rs",
            "pub struct Duplicate {\n    pub second: u32,\n}\n",
        ),
    ]);
    let remote = scripted_gateway(Arc::new(|method, params| {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
        match method {
            "workspace/symbol" => serde_json::json!([]),
            "textDocument/hover" if uri.ends_with("src/lib.rs") => {
                answers::hover("fn inner_helper()")
            }
            _ => serde_json::Value::Null,
        }
    }))
    .await;
    let root = ws.root();
    let lost_def = text_of(
        &execute_tool(
            remote,
            &root,
            "code_definition",
            serde_json::json!({ "symbol": "Lost" }),
        )
        .await
        .expect("single unindexed Rust declaration returns syntax-only definition body (#1754)"),
    );
    assert!(
        lost_def.contains("src/orphan.rs:3:12 (syntax-only, outside analyzer module graph)"),
        "{lost_def}"
    );
    assert!(lost_def.contains("pub struct Lost {"), "{lost_def}");
    assert!(lost_def.contains("pub at: u64,"), "{lost_def}");

    let lost_pos_def = text_of(
        &execute_tool(
            remote,
            &root,
            "code_definition",
            serde_json::json!({ "path": "src/orphan.rs", "line": 3, "character": 12 }),
        )
        .await
        .expect("positional definition on unindexed Rust declaration succeeds"),
    );
    assert!(
        lost_pos_def.contains("src/orphan.rs:3:12 (syntax-only, outside analyzer module graph)"),
        "{lost_pos_def}"
    );
    assert!(lost_pos_def.contains("pub struct Lost {"), "{lost_pos_def}");

    let dup_ambiguous = text_of(
        &execute_tool(
            remote,
            &root,
            "code_definition",
            serde_json::json!({ "symbol": "Duplicate" }),
        )
        .await
        .expect("multiple unindexed Rust declarations report ambiguity"),
    );
    assert!(
        dup_ambiguous.contains(
            "`Duplicate` is ambiguous (2 candidates); qualify it (Type::name) or pass `path`:"
        ),
        "{dup_ambiguous}"
    );
    assert!(dup_ambiguous.contains("src/orphan.rs"), "{dup_ambiguous}");
    assert!(
        dup_ambiguous.contains("src/orphan_two.rs"),
        "{dup_ambiguous}"
    );

    let dup_disambiguated = text_of(
        &execute_tool(
            remote,
            &root,
            "code_definition",
            serde_json::json!({ "symbol": "Duplicate", "path": "src/orphan_two.rs" }),
        )
        .await
        .expect("path disambiguates unindexed Rust declaration"),
    );
    assert!(
        dup_disambiguated
            .contains("src/orphan_two.rs:1:12 (syntax-only, outside analyzer module graph)"),
        "{dup_disambiguated}"
    );
    assert!(
        dup_disambiguated.contains("pub second: u32,"),
        "{dup_disambiguated}"
    );

    let lost_refs = execute_tool(
        remote,
        &root,
        "code_references",
        serde_json::json!({ "symbol": "Lost" }),
    )
    .await
    .expect_err("no symbol in the index for references");
    let text = format!("{lost_refs:#}");
    assert!(
        text.starts_with("no symbol named `Lost` in the workspace index"),
        "{text}"
    );
    assert!(
        text.contains(
            "`Lost` is declared at src/orphan.rs:3:12 (`pub struct Lost {`), in a file the analyzer does not load"
        ),
        "{text}"
    );

    let listed = text_of(
        &execute_tool(
            remote,
            &root,
            "code_symbols",
            serde_json::json!({ "query": "inner_helper" }),
        )
        .await
        .expect("the search"),
    );
    assert!(
        listed.contains("No symbols match `inner_helper`.\n`inner_helper` is declared at src/lib.rs:2:8 (`fn inner_helper() {}`), which the analyzer sees but its index does not list"),
        "{listed}"
    );

    let nowhere = execute_tool(
        remote,
        &root,
        "code_definition",
        serde_json::json!({ "symbol": "Nowhere" }),
    )
    .await
    .expect_err("declared nowhere");
    assert!(
        !format!("{nowhere:#}").contains("declared at"),
        "{nowhere:#}"
    );
}

/// `also_in` searches other checkouts too: each resolves the name to its own declaration, every
/// answer is under its checkout's directory, and one that fails does not hide the others (#375).
#[tokio::test]
async fn references_with_also_in_answer_for_every_checkout() {
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"x\"\nversion = \"0.1.0\"\n",
        ),
        ("src/lib.rs", "pub fn shared() {}\n"),
    ];
    let first = Workspace::new(&files);
    let second = Workspace::new(&files);
    let (lib_a, lib_b) = (first.path("src/lib.rs"), second.path("src/lib.rs"));
    let (a, b) = (lib_a.clone(), lib_b.clone());
    let remote = scripted_gateway(Arc::new(move |method, params| {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
        match method {
            "workspace/symbol" => serde_json::json!([
                answers::symbol("shared", 12, &a, 1, 8),
                answers::symbol("shared", 12, &b, 1, 8)
            ]),
            "textDocument/references" if uri == answers::uri(&a) => {
                answers::locations(&a, &[(3, 5), (7, 9)])
            }
            "textDocument/references" if uri == answers::uri(&b) => {
                answers::locations(&b, &[(4, 1)])
            }
            _ => serde_json::Value::Null,
        }
    }))
    .await;
    let second_root = second.root();
    let text = text_of(
        &execute_tool(
            remote,
            &first.root(),
            "code_references",
            serde_json::json!({
                "symbol": "shared",
                "also_in": [second_root.to_string_lossy(), "/no/such/checkout"]
            }),
        )
        .await
        .expect("the references"),
    );
    let canonical = |p: &std::path::Path| std::fs::canonicalize(p).unwrap().display().to_string();
    assert!(
        text.contains(&format!(
            "== {} ==\nFound 2 reference(s)",
            first.root().display()
        )),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "== {} ==\nFound 1 reference(s)",
            canonical(&second_root)
        )),
        "{text}"
    );
    assert!(
        text.contains("== /no/such/checkout ==\nnot a directory"),
        "{text}"
    );
    assert!(text.ends_with("3 reference(s) in 3 checkout(s)"), "{text}");

    // A position is a place in one checkout.
    let err = execute_tool(
        remote,
        &first.root(),
        "code_references",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8, "also_in": ["/tmp"] }),
    )
    .await
    .expect_err("a position with also_in");
    assert!(
        format!("{err:#}").contains("`also_in` goes with `symbol`"),
        "{err:#}"
    );
}

/// A Swift `extension` of a type is listed by the index under the type's name; the type's own
/// declaration is the answer, not an ambiguity between the two (#358).
#[tokio::test]
async fn a_types_extension_does_not_make_its_name_ambiguous() {
    let ws = Workspace::new(&[
        ("Package.swift", "// swift-tools-version:5.9\n"),
        (
            "Sources/App/Session.swift",
            "public final class Session {}\n",
        ),
        (
            "Sources/App/Transport.swift",
            "extension Session: CustomStringConvertible {\n    public var description: String { \"\" }\n}\n",
        ),
    ]);
    let class = ws.path("Sources/App/Session.swift");
    let extension = ws.path("Sources/App/Transport.swift");
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" => serde_json::json!([
            answers::symbol("Session", 3, &extension, 1, 11),
            answers::symbol("Session", 5, &class, 1, 20),
        ]),
        "textDocument/hover" => hover_naming_its_file(params),
        _ => serde_json::Value::Null,
    }))
    .await;
    let text = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_hover",
            serde_json::json!({ "symbol": "Session" }),
        )
        .await
        .expect("the class resolves"),
    );
    assert!(text.contains("Sources/App/Session.swift"), "{text}");
}

/// A search given the path of a nested project whose server keeps no index finds what that
/// project declares, through the outlines of its files that name it (#358).
#[tokio::test]
async fn a_symbol_search_in_a_project_without_an_index_reads_its_outlines() {
    let (ws, remote) = a_swift_package_without_an_index("apkg", &[]).await;
    let text = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_symbols",
            serde_json::json!({ "query": "DeclaredThing", "path": "apkg" }),
        )
        .await
        .expect("the search runs"),
    );
    assert!(
        text.contains("DeclaredThing") && text.contains("Sources/Pkg/Thing.swift"),
        "{text}"
    );
}

/// A nested outline answer (`children`, as sourcekit-lsp, clangd, pyright and the TypeScript
/// server give) lists the members down to `max_depth`, not only the top-level types, and a
/// function's own variables stay hidden (#358).
#[tokio::test]
async fn a_nested_outline_lists_members_down_to_the_depth_asked() {
    let ws = Workspace::new(&[
        ("Package.swift", "// swift-tools-version:5.9\n"),
        (
            "Sources/App/Session.swift",
            "final class Session {\n    var state = 0\n    func connect() {\n        let attempt = 1\n    }\n}\n",
        ),
    ]);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/documentSymbol" => serde_json::json!([{
            "name": "Session", "kind": 5, "range": lines(0, 5), "selectionRange": lines(0, 0),
            "children": [
                { "name": "state", "kind": 7, "range": lines(1, 1), "selectionRange": lines(1, 1), "children": [] },
                { "name": "connect()", "kind": 6, "range": lines(2, 4), "selectionRange": lines(2, 2), "children": [
                    { "name": "attempt", "kind": 13, "range": lines(3, 3), "selectionRange": lines(3, 3), "children": [] }
                ] }
            ]
        }]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let root = ws.root();
    let outline = |depth: u64| {
        execute_tool(
            remote,
            &root,
            "code_outline",
            serde_json::json!({ "path": "Sources/App/Session.swift", "max_depth": depth }),
        )
    };

    let two = text_of(&outline(2).await.expect("the outline"));
    assert!(two.contains("[Class] Session (line 1)"), "{two}");
    assert!(two.contains("[Property] state (line 2)"), "{two}");
    assert!(two.contains("[Method] connect() (line 3)"), "{two}");
    assert!(
        !two.contains("attempt"),
        "a function's own variable is hidden: {two}"
    );
    assert!(two.contains("1 local variable(s) hidden"), "{two}");

    let one = text_of(&outline(1).await.expect("the outline"));
    assert!(
        one.contains("[Class] Session") && !one.contains("connect()"),
        "{one}"
    );
}

/// `code_symbols` lists the names that hold the query before the ones that only have its
/// letters in order, and leaves those out when there is anything better (#326).
#[tokio::test]
async fn names_that_hold_the_query_come_before_fuzzy_ones() {
    let ws = workspace();
    let lib = write(&ws, "src/lib.rs", "pub fn a() {}\n");
    commit(&ws);
    let path = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "workspace/symbol" => serde_json::Value::Array(vec![
            answers::symbol("a_migration_checks_what_types_check", 12, &path, 1, 8),
            answers::symbol("start_watcher", 12, &path, 2, 8),
            answers::symbol("watcher", 12, &path, 3, 8),
            answers::symbol("watchers_seen", 12, &path, 4, 8),
        ]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let text = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_symbols",
            serde_json::json!({ "query": "watcher" }),
        )
        .await
        .expect("symbols"),
    );
    let order: Vec<usize> = ["watcher —", "watchers_seen", "start_watcher"]
        .iter()
        .map(|name| text.find(name).unwrap_or_else(|| panic!("{name}: {text}")))
        .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{text}");
    assert!(!text.contains("a_migration"), "{text}");
    assert!(
        text.contains("1 more only have its letters in order"),
        "{text}"
    );
}

/// The index answers a name with fuzzy matches too. A name that only a fuzzy match answers is
/// not resolved to it (#253): the error names the closest names instead, nearest first.
#[tokio::test]
async fn a_name_only_fuzzy_hits_answer_is_refused_with_the_closest_names() {
    let ws = Workspace::new(&[(
        "src/lib.rs",
        "pub fn query_with_text_opens_a_private_overlay() {}\npub fn relay() {}\n",
    )]);
    let root = ws.root();
    let lib = root.join("src/lib.rs");
    let gateway = ScriptedGateway::start(move |method, _| match method {
        "workspace/symbol" => serde_json::json!([
            answers::symbol("query_with_text_opens_a_private_overlay", 12, &lib, 1, 8),
            answers::symbol("relay", 12, &lib, 2, 8),
        ]),
        _ => serde_json::Value::Null,
    })
    .await;
    let err = prod_code_mcp::tools::resolve_symbol(gateway.addr(), &root, "relaid_files", None)
        .await
        .expect_err("no hit is called `relaid_files`");
    assert_eq!(
        format!("{err:#}"),
        "no symbol named `relaid_files` in the workspace index; did you mean: relay, \
         query_with_text_opens_a_private_overlay"
    );
}

/// A struct field is not in rust-analyzer's index. `Type::field` resolves through the outline
/// of the type's file, as a child of the type, and `Type::method` as a child of an `impl`
/// block for it; both the nested outline of a language server and the flat one of the
/// gateway's own engine are read. A fuzzy hit for the member's name is not taken.
#[tokio::test]
async fn a_qualified_field_resolves_through_the_types_outline() {
    let source = "pub struct RemoteOutcome {\n    pub relaid_files: usize,\n}\n\nimpl RemoteOutcome {\n    pub fn merge(&mut self) {}\n}\n\npub fn relay_files_elsewhere() {}\n";
    let ws = Workspace::new(&[("src/lib.rs", source)]);
    let root = ws.root();
    let lib = root.join("src/lib.rs");

    let index = {
        let lib = lib.clone();
        move |params: &serde_json::Value| match params.get("query").and_then(|q| q.as_str()) {
            Some("relaid_files") => {
                serde_json::json!([answers::symbol("relay_files_elsewhere", 12, &lib, 9, 8)])
            }
            Some("RemoteOutcome") => {
                serde_json::json!([answers::symbol("RemoteOutcome", 23, &lib, 1, 12)])
            }
            _ => serde_json::json!([]),
        }
    };
    let mut ty = answers::document_symbol("RemoteOutcome", 23, 1, 3, 12);
    ty["children"] = serde_json::json!([answers::document_symbol("relaid_files", 8, 2, 2, 9)]);
    let mut imp = answers::document_symbol("impl RemoteOutcome", 19, 5, 7, 6);
    imp["children"] = serde_json::json!([answers::document_symbol("merge", 6, 6, 6, 12)]);
    let nested = serde_json::json!([
        ty,
        imp,
        answers::document_symbol("relay_files_elsewhere", 12, 9, 9, 8)
    ]);
    let script = index.clone();
    let gateway = ScriptedGateway::start(move |method, params| match method {
        "workspace/symbol" => script(params),
        "textDocument/documentSymbol" => nested.clone(),
        _ => serde_json::Value::Null,
    })
    .await;
    let field = prod_code_mcp::tools::resolve_symbol(
        gateway.addr(),
        &root,
        "RemoteOutcome::relaid_files",
        None,
    )
    .await
    .expect("the field is a child of the type");
    assert_eq!(
        (field.path.clone(), field.line, field.col, field.kind),
        (lib.clone(), 2, 9, "Field")
    );
    let method =
        prod_code_mcp::tools::resolve_symbol(gateway.addr(), &root, "RemoteOutcome::merge", None)
            .await
            .expect("the method is a child of the type's impl block");
    assert_eq!((method.line, method.col), (6, 12));

    let uri = format!("file://{}", lib.display());
    let flat_entry = |name: &str, kind: u32, line: u32, col: u32, container: &str| {
        serde_json::json!({
            "name": name,
            "kind": kind,
            "location": { "uri": uri, "range": {
                "start": { "line": line - 1, "character": col - 1 },
                "end": { "line": line - 1, "character": 0 }
            } },
            "containerName": container
        })
    };
    let flat = serde_json::json!([
        flat_entry("RemoteOutcome", 23, 1, 12, "pub struct RemoteOutcome"),
        flat_entry("relaid_files", 8, 2, 9, "RemoteOutcome"),
        flat_entry("impl RemoteOutcome", 19, 5, 6, "impl RemoteOutcome"),
        flat_entry("merge", 6, 6, 12, "impl RemoteOutcome"),
    ]);
    let gateway = ScriptedGateway::start(move |method, params| match method {
        "workspace/symbol" => index(params),
        "textDocument/documentSymbol" => flat.clone(),
        _ => serde_json::Value::Null,
    })
    .await;
    let field = prod_code_mcp::tools::resolve_symbol(
        gateway.addr(),
        &root,
        "RemoteOutcome::relaid_files",
        None,
    )
    .await
    .expect("a flat outline names the field's type as its container");
    assert_eq!((field.path, field.line, field.col), (lib.clone(), 2, 9));
    let method =
        prod_code_mcp::tools::resolve_symbol(gateway.addr(), &root, "RemoteOutcome::merge", None)
            .await
            .expect("a flat outline names the impl block as the method's container");
    assert_eq!((method.line, method.col), (6, 12));
}

/// Among several hits, the one whose name is exactly the requested one wins: a prefix match
/// (`records`) is not a candidate, and a hit that differs only in case (`Record`) loses to the
/// exact spelling while still answering its own.
#[tokio::test]
async fn an_exact_hit_wins_over_the_others() {
    let ws = Workspace::new(&[(
        "src/lib.rs",
        "pub fn records() {}\npub fn record() {}\npub struct Record;\n",
    )]);
    let root = ws.root();
    let lib = root.join("src/lib.rs");
    let path = lib.clone();
    let gateway = ScriptedGateway::start(move |method, _| match method {
        "workspace/symbol" => serde_json::json!([
            answers::symbol("records", 12, &path, 1, 8),
            answers::symbol("record", 12, &path, 2, 8),
            answers::symbol("Record", 23, &path, 3, 12),
        ]),
        _ => serde_json::Value::Null,
    })
    .await;
    let hit = prod_code_mcp::tools::resolve_symbol(gateway.addr(), &root, "record", None)
        .await
        .expect("the exact spelling wins");
    assert_eq!((hit.path, hit.line, hit.col), (lib.clone(), 2, 8));
    let hit = prod_code_mcp::tools::resolve_symbol(gateway.addr(), &root, "Record", None)
        .await
        .expect("the exact spelling wins");
    assert_eq!((hit.line, hit.col), (3, 12));
}

/// A dependency type is listed twice by the index, at its definition and at the `pub use` that
/// re-exports it. Its source is only on the node, so the resolver reads it from the gateway to
/// tell them apart, and the answer is the definition (#271).
#[tokio::test]
async fn a_dependency_type_resolves_past_its_reexport_read_from_the_node() {
    let ws = Workspace::new(&[("src/lib.rs", "pub fn local() {}\n")]);
    let root = ws.root();
    let registry = std::path::PathBuf::from("/nonexistent-registry/tokio-util/src/codec");
    let definition = registry.join("framed.rs");
    let reexport = registry.join("mod.rs");
    let mut source = vec![String::new(); 400];
    source[37] = "pub struct Framed<T, U> {".to_string();
    source[340] = "pub use self::framed::{Framed, FramedParts};".to_string();
    let source = source.join("\n");
    let (def, re) = (definition.clone(), reexport.clone());
    let gateway = ScriptedGateway::start(move |method, _| match method {
        "workspace/symbol" => serde_json::json!([
            answers::symbol("Framed", 23, &re, 341, 24),
            answers::symbol("Framed", 23, &def, 38, 12),
        ]),
        "prod-code/readFile" => serde_json::json!(source),
        "textDocument/hover" => answers::hover("```rust\npub struct Framed<T, U>\n```"),
        _ => serde_json::Value::Null,
    })
    .await;
    let hit = prod_code_mcp::tools::resolve_symbol(gateway.addr(), &root, "Framed", None)
        .await
        .expect("the re-export is not a second candidate");
    assert_eq!((hit.path, hit.line, hit.col), (definition, 38, 12));

    // A position query on that file is sent without opening it here: the node's analyzer
    // already has it, and reading it on this machine would fail.
    let hover = execute_tool(
        gateway.addr(),
        &root,
        "code_hover",
        serde_json::json!({ "symbol": "Framed" }),
    )
    .await
    .expect("a hover on a file that exists only on the node");
    assert!(!hover.is_error, "{}", text_of(&hover));
}

/// A server that decorates the names it lists (`bar()`, `Api.baz`) still answers the bare
/// name, and `bar` is not confused with `barrel()`.
#[tokio::test]
async fn a_decorated_server_name_matches_the_bare_name() {
    let ws = Workspace::new(&[(
        "src/lib.rs",
        "pub fn bar() {}\npub fn barrel() {}\npub fn baz() {}\n",
    )]);
    let root = ws.root();
    let lib = root.join("src/lib.rs");
    let path = lib.clone();
    let gateway = ScriptedGateway::start(move |method, _| match method {
        "workspace/symbol" => serde_json::json!([
            answers::symbol("barrel()", 12, &path, 2, 8),
            answers::symbol("bar()", 12, &path, 1, 8),
            answers::symbol("Api.baz", 6, &path, 3, 8),
        ]),
        _ => serde_json::Value::Null,
    })
    .await;
    let hit = prod_code_mcp::tools::resolve_symbol(gateway.addr(), &root, "bar", None)
        .await
        .expect("`bar()` is `bar`");
    assert_eq!((hit.path, hit.line, hit.col), (lib.clone(), 1, 8));
    let hit = prod_code_mcp::tools::resolve_symbol(gateway.addr(), &root, "baz", None)
        .await
        .expect("`Api.baz` is `baz`");
    assert_eq!((hit.line, hit.col), (3, 8));
}

// ---------------------------------------------------------------------------------------
// Diagnostics and edit validation.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn code_diagnostics_reports_errors_and_warnings() {
    let ws = workspace();
    write(&ws, "src/lib.rs", "pub fn a() {}\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/diagnostic" => answers::error_at(1, 8, "E0308", "mismatched types"),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_diagnostics",
        serde_json::json!({ "path": "src/lib.rs" }),
    )
    .await
    .expect("the query runs");
    assert!(result.is_error);
    let text = text_of(&result);
    assert!(text.contains("1 error(s), 0 warning(s)"), "{text}");
    assert!(text.contains("E0308"), "{text}");
}

#[tokio::test]
async fn code_validate_edit_checks_proposed_text_without_writing() {
    let ws = workspace();
    let lib = write(&ws, "src/lib.rs", "pub fn a() {}\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edit",
        serde_json::json!({ "path": "src/lib.rs", "new_text": "pub fn b() {}\n" }),
    )
    .await
    .expect("validation runs");
    assert!(!result.is_error);
    assert!(text_of(&result).contains("0 error(s), 0 warning(s)"));
    assert_eq!(std::fs::read_to_string(&lib).unwrap(), "pub fn a() {}\n");
}

#[tokio::test]
async fn code_validate_edit_stream_chunks_intercepts_invalid_methods() {
    let ws = workspace();
    let _lib = write(&ws, "src/lib.rs", "pub struct Client;\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/diagnostic" => serde_json::json!({
            "kind": "full",
            "items": [{
                "severity": 1,
                "code": "unresolved-method",
                "message": "no method named `hallucinated_execute` found for struct `Client`",
                "range": {
                    "start": { "line": 2, "character": 4 },
                    "end": { "line": 2, "character": 24 }
                }
            }]
        }),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edit",
        serde_json::json!({
            "path": "src/lib.rs",
            "stream_chunks": [
                "pub struct Client;\n",
                "impl Client {\n",
                "    pub fn run(&self) {\n",
                "        self.hallucinated_execute();\n",
                "    }\n",
                "}\n"
            ]
        }),
    )
    .await
    .expect("stream validation executes");
    assert!(result.is_error);
    let text = text_of(&result);
    assert!(text.contains("INTERCEPT"), "{text}");
    assert!(text.contains("hallucinated_execute"), "{text}");
}

#[tokio::test]
async fn code_validate_edit_incremental_chunk_feeding_defers_prefix_methods_until_close() {
    let ws = workspace();
    let _lib = write(&ws, "src/lib.rs", "pub struct Client;\n");
    commit(&ws);
    let last_text = Arc::new(std::sync::Mutex::new(String::new()));
    let text_clone = Arc::clone(&last_text);
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "textDocument/didOpen" => {
            if let Some(t) = params
                .pointer("/textDocument/text")
                .and_then(|v| v.as_str())
            {
                *text_clone.lock().unwrap() = t.to_string();
            }
            serde_json::Value::Null
        }
        "textDocument/didChange" => {
            if let Some(changes) = params.pointer("/contentChanges").and_then(|v| v.as_array()) {
                if let Some(t) = changes
                    .last()
                    .and_then(|c| c.get("text"))
                    .and_then(|v| v.as_str())
                {
                    *text_clone.lock().unwrap() = t.to_string();
                }
            }
            serde_json::Value::Null
        }
        "textDocument/diagnostic" => {
            let current = text_clone.lock().unwrap().clone();
            if current.contains("self.late_method()")
                && !(current.contains("trait Late") && current.contains("impl Late for Client"))
            {
                serde_json::json!({
                    "kind": "full",
                    "items": [{
                        "severity": 1,
                        "code": "unresolved-method",
                        "message": "no method named `late_method` found for struct `Client`",
                        "range": {
                            "start": { "line": 2, "character": 4 },
                            "end": { "line": 2, "character": 16 }
                        }
                    }]
                })
            } else {
                answers::no_diagnostics()
            }
        }
        _ => serde_json::Value::Null,
    }))
    .await;

    let sid = "session-test-intercept";
    // Chunk 1
    let r1 = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edit",
        serde_json::json!({
            "path": "src/lib.rs",
            "chunk": "pub struct Client;\n",
            "session_id": sid,
            "reset": true
        }),
    )
    .await
    .expect("chunk 1 executes");
    assert!(!r1.is_error, "chunk 1 should pass: {}", text_of(&r1));

    // The call is currently unresolved, but a later trait declaration can make this prefix valid.
    let r2 = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edit",
        serde_json::json!({
            "path": "src/lib.rs",
            "chunk": "impl Client {\n    pub fn run(&self) {\n        self.late_method();\n    }\n}\n",
            "session_id": sid
        }),
    )
    .await
    .expect("chunk 2 executes");
    assert!(
        !r2.is_error,
        "an incomplete source prefix is not intercepted"
    );
    let t2 = text_of(&r2);
    assert!(t2.contains("provisional error(s)"), "{t2}");

    let r3 = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edit",
        serde_json::json!({
            "path": "src/lib.rs",
            "chunk": "trait Late { fn late_method(&self); }\nimpl Late for Client { fn late_method(&self) {} }\n",
            "session_id": sid,
            "close": true
        }),
    )
    .await
    .expect("the later declaration completes the source unit");
    assert!(
        !r3.is_error,
        "the complete valid source is accepted: {}",
        text_of(&r3)
    );
}

#[tokio::test]
async fn code_validate_edit_incremental_chunk_feeding_clean_completion() {
    let ws = workspace();
    let _lib = write(&ws, "src/lib.rs", "pub struct Client;\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;

    let sid = "session-test-clean";
    let r1 = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edit",
        serde_json::json!({
            "path": "src/lib.rs",
            "chunk": "pub struct Client;\n",
            "session_id": sid,
            "reset": true
        }),
    )
    .await
    .expect("chunk 1 executes");
    assert!(!r1.is_error);

    let r2 = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edit",
        serde_json::json!({
            "path": "src/lib.rs",
            "chunk": "impl Client {\n    pub fn run(&self) {}\n}\n",
            "session_id": sid,
            "close": true
        }),
    )
    .await
    .expect("chunk 2 executes");
    assert!(!r2.is_error);
    let t2 = text_of(&r2);
    assert!(t2.contains("stream generation validated clean"), "{t2}");
}

#[tokio::test]
async fn code_validate_edit_stream_sessions_isolated_across_files() {
    let ws = workspace();
    let _lib = write(&ws, "src/lib.rs", "pub struct Client;\n");
    let _other = write(&ws, "src/other.rs", "pub struct Server;\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;

    // Both use the same session_id "shared-turn", but on different files
    let r1 = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edit",
        serde_json::json!({
            "path": "src/lib.rs",
            "chunk": "pub struct Client;\n",
            "session_id": "shared-turn",
            "reset": true
        }),
    )
    .await
    .expect("chunk lib executes");
    assert!(!r1.is_error);

    let r2 = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edit",
        serde_json::json!({
            "path": "src/other.rs",
            "chunk": "pub struct Server;\n",
            "session_id": "shared-turn",
            "reset": true
        }),
    )
    .await
    .expect("chunk other executes");
    assert!(!r2.is_error);

    // lib chunk 2 closes cleanly and has only Client content
    let r3 = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edit",
        serde_json::json!({
            "path": "src/lib.rs",
            "chunk": "impl Client { pub fn hello(&self) {} }\n",
            "session_id": "shared-turn",
            "close": true
        }),
    )
    .await
    .expect("chunk lib close executes");
    assert!(!r3.is_error);
    assert!(text_of(&r3).contains("stream generation validated clean"));
}

#[tokio::test]
async fn code_validate_edit_first_chunk_without_session_id_starts_a_session() {
    let ws = workspace();
    write(
        &ws,
        "Cargo.toml",
        "[package]\nname = \"t\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(&ws, "src/lib.rs", "pub struct Client;\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;

    let result = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edit",
        serde_json::json!({
            "path": "src/lib.rs",
            "chunk": "pub struct Client;\n"
        }),
    )
    .await
    .expect("an anonymous first chunk starts a session");

    assert!(!result.is_error);
    assert!(text_of(&result).contains("Stream chunk 1 [stream-"));
}

#[tokio::test]
async fn code_validate_edit_stream_chunk_limit_enforced() {
    let ws = workspace();
    let _lib = write(&ws, "src/lib.rs", "pub struct Client;\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;

    let oversized_chunk = "x".repeat(prod_code_mcp::diagnostics::MAX_STREAM_CHUNK_BYTES + 10);
    let err = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edit",
        serde_json::json!({
            "path": "src/lib.rs",
            "chunk": oversized_chunk,
            "session_id": "s-limit",
            "reset": true
        }),
    )
    .await;
    assert!(err.is_err());
    let err_str = format!("{:#}", err.unwrap_err());
    assert!(err_str.contains("exceeds maximum limit"), "{err_str}");
}

#[tokio::test]
async fn code_validate_edit_stream_session_tombstone_prevents_lost_prefix() {
    let ws = workspace();
    let _lib = write(&ws, "src/lib.rs", "pub struct Client;\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;

    // 1. Initial chunk
    let r1 = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edit",
        serde_json::json!({
            "path": "src/lib.rs",
            "chunk": "pub struct Client;\n",
            "session_id": "s-tomb",
            "reset": true
        }),
    )
    .await
    .expect("initial chunk succeeds");
    assert!(!r1.is_error);

    // 2. Final chunk closes the session and adds tombstone
    let r2 = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edit",
        serde_json::json!({
            "path": "src/lib.rs",
            "chunk": "impl Client { pub fn hello(&self) {} }\n",
            "session_id": "s-tomb",
            "close": true
        }),
    )
    .await
    .expect("close chunk succeeds");
    assert!(!r2.is_error);

    // 3. Subsequent chunk with same session_id without reset: true must be rejected via tombstone
    let err = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edit",
        serde_json::json!({
            "path": "src/lib.rs",
            "chunk": "impl Client { pub fn extra(&self) {} }\n",
            "session_id": "s-tomb"
        }),
    )
    .await;
    assert!(
        err.is_err(),
        "expected chunk to be rejected because session is tombstoned"
    );
    let err_str = format!("{:#}", err.unwrap_err());
    assert!(
        err_str.contains("has expired or was terminated"),
        "error must mention expiration/termination: {err_str}"
    );

    // 4. Passing reset: true clears tombstone and allows restart
    let r3 = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edit",
        serde_json::json!({
            "path": "src/lib.rs",
            "chunk": "pub struct Client;\n",
            "session_id": "s-tomb",
            "reset": true
        }),
    )
    .await
    .expect("reset chunk succeeds");
    assert!(!r3.is_error);
}

#[tokio::test]
async fn code_validate_edit_stream_tombstones_capacity_bounded_and_evicted_sessions_rejected() {
    let ws = workspace();
    let _lib = write(&ws, "src/lib.rs", "pub struct Client;\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;

    let mgr = prod_code_mcp::diagnostics::stream_manager();
    let root = ws.root();
    let file = root.join("src/lib.rs");

    // Feed and close MAX_STREAM_TOMBSTONES + 50 sessions
    let total = prod_code_mcp::diagnostics::MAX_STREAM_TOMBSTONES + 50;
    for i in 0..total {
        let sid = format!("tomb-cap-{i}");
        let res = mgr
            .feed_chunk(
                remote,
                &root,
                &file,
                &sid,
                "pub struct Client;\n",
                true,
                true,
                false,
            )
            .await
            .expect("feed and close succeeds");
        assert!(!res.intercepted);
    }

    // Verify tombstone map is bounded by MAX_STREAM_TOMBSTONES
    let count = mgr.tombstone_count();
    assert!(
        count <= prod_code_mcp::diagnostics::MAX_STREAM_TOMBSTONES,
        "tombstone count {count} must not exceed limit {}",
        prod_code_mcp::diagnostics::MAX_STREAM_TOMBSTONES
    );

    // Session 0 was the earliest, so its tombstone has been evicted by LRU capacity
    // Feeding a chunk without reset: true to the evicted session must STILL be rejected!
    let evicted_err = mgr
        .feed_chunk(
            remote,
            &root,
            &file,
            "tomb-cap-0",
            "impl Client {}\n",
            false,
            false,
            false,
        )
        .await;
    assert!(
        evicted_err.is_err(),
        "evicted session without reset must be rejected"
    );
    let err_msg = format!("{:#}", evicted_err.unwrap_err());
    assert!(
        err_msg.contains("not found or was evicted")
            || err_msg.contains("has expired or was terminated"),
        "error must mention eviction/expiration: {err_msg}"
    );

    // But passing reset: true allows starting fresh
    let restarted = mgr
        .feed_chunk(
            remote,
            &root,
            &file,
            "tomb-cap-0",
            "pub struct Client;\n",
            true,
            true,
            false,
        )
        .await
        .expect("reset allows restarting evicted session");
    assert!(!restarted.intercepted);
}

#[tokio::test]
async fn code_validate_edit_stream_session_private_permissions_and_expiry_disk_protection() {
    let ws = workspace();
    let _lib = write(&ws, "src/lib.rs", "pub struct Client;\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;

    let mgr = prod_code_mcp::diagnostics::StreamSessionManager::new();
    let root = ws.root();
    let file = root.join("src/lib.rs");
    let sid = "session-sec-test";

    // 1. Feed chunk to write session to disk
    let r1 = mgr
        .feed_chunk(
            remote,
            &root,
            &file,
            sid,
            "pub struct Client;\n",
            false,
            true,
            false,
        )
        .await
        .expect("feed initial chunk");
    assert!(!r1.intercepted);

    // 2. Verify private directory and file permissions on Unix
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = if let Some(cache_home) = std::env::var_os("XDG_CACHE_HOME") {
            std::path::PathBuf::from(cache_home).join("prod-code/stream-sessions")
        } else if let Some(home) = std::env::var_os("HOME") {
            let home = std::path::PathBuf::from(home);
            if cfg!(target_os = "macos") {
                home.join("Library/Caches/prod-code/stream-sessions")
            } else {
                home.join(".cache/prod-code/stream-sessions")
            }
        } else {
            let user = std::env::var("USER").unwrap_or_else(|_| "default".to_string());
            std::env::temp_dir().join(format!("prod-code-{user}-stream-sessions"))
        };

        let dir_meta = std::fs::metadata(&dir).expect("session dir metadata");
        let dir_mode = dir_meta.permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "session dir must have 0700 permissions");

        let mut found_file = false;
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("session") {
                    let file_meta = std::fs::metadata(&path).expect("file metadata");
                    let file_mode = file_meta.permissions().mode() & 0o777;
                    assert_eq!(file_mode, 0o600, "session file must have 0600 permissions");
                    found_file = true;
                }
            }
        }
        assert!(found_file, "must have found at least one session file");
    }

    // 3. Stale session pruning removes backing file from disk and inserts tombstone
    mgr.prune_stale(std::time::Duration::from_millis(0));

    // 4. Stale session cannot be resurrected without reset: true
    let res_err = mgr
        .feed_chunk(
            remote,
            &root,
            &file,
            sid,
            "impl Client {}\n",
            false,
            false,
            false,
        )
        .await;
    assert!(
        res_err.is_err(),
        "expired session without reset: true must be rejected"
    );
    let err_text = format!("{:#}", res_err.unwrap_err());
    assert!(
        err_text.contains("has expired or was terminated"),
        "error must report expiration: {err_text}"
    );

    // 5. Reset: true allows clean restart
    let restarted = mgr
        .feed_chunk(
            remote,
            &root,
            &file,
            sid,
            "pub struct Client;\n",
            true,
            true,
            false,
        )
        .await
        .expect("reset: true allows starting clean");
    assert!(!restarted.intercepted);
}

#[tokio::test]
async fn code_validate_edit_stream_chunks_validates_clean() {
    let ws = workspace();
    let _lib = write(&ws, "src/lib.rs", "pub struct Client;\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edit",
        serde_json::json!({
            "path": "src/lib.rs",
            "stream_chunks": [
                "pub struct Client;\n",
                "impl Client {\n",
                "    pub fn run(&self) {}\n",
                "}\n"
            ]
        }),
    )
    .await
    .expect("stream validation executes");
    assert!(!result.is_error);
    let text = text_of(&result);
    assert!(text.contains("stream generation validated clean"), "{text}");
}

#[tokio::test]
async fn code_validate_edit_borrow_check_verifies_proof() {
    let ws = workspace();
    let _lib = write(&ws, "src/lib.rs", "pub fn a() {}\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;
    let res = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edit",
        serde_json::json!({
            "path": "src/lib.rs",
            "new_text": "pub fn a() -> u32 { 42 }\n"
        }),
    )
    .await
    .expect("validate edit runs");
    assert!(!res.is_error);
    assert!(text_of(&res).contains("0 error(s), 0 warning(s)"));
}

/// Every session a validation opens, the one that reads the file as it is on disk included,
/// asks for the validation engine: that is the engine the gateway warms, and the main engine
/// is cold for a large file's diagnostics after a restart (#235).
#[tokio::test]
async fn a_validation_asks_only_the_validation_engine() {
    let ws = workspace();
    write(&ws, "src/lib.rs", "pub fn a() {}\n");
    write(&ws, "src/other.rs", "pub fn b() {}\n");
    commit(&ws);
    let purposes: Arc<std::sync::Mutex<Vec<Option<String>>>> = Arc::default();
    let seen = Arc::clone(&purposes);
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "prod-code/handshake" => {
            let purpose = params
                .get("purpose")
                .and_then(|p| p.as_str())
                .map(str::to_string);
            seen.lock().unwrap().push(purpose);
            serde_json::Value::Null
        }
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;
    for (tool, args) in [
        (
            "code_validate_edit",
            serde_json::json!({ "path": "src/lib.rs", "new_text": "pub fn b() {}\n" }),
        ),
        (
            "code_validate_edits",
            serde_json::json!({
                "edits": [ { "path": "src/lib.rs", "new_text": "pub fn a2() {}\n" } ],
                "also_check": [ "src/other.rs" ]
            }),
        ),
    ] {
        let result = execute_tool(remote, &ws.root(), tool, args)
            .await
            .expect("validation runs");
        assert!(!result.is_error, "{}", text_of(&result));
    }
    let purposes = purposes.lock().unwrap().clone();
    assert!(
        purposes.len() >= 4,
        "two sessions per validation: {purposes:?}"
    );
    assert!(
        purposes
            .iter()
            .all(|p| p.as_deref() == Some(prod_code_protocol::PURPOSE_VALIDATION)),
        "{purposes:?}"
    );
}

#[tokio::test]
async fn code_validate_edits_checks_several_files_together() {
    let ws = workspace();
    write(&ws, "src/lib.rs", "pub fn a() {}\n");
    write(&ws, "src/other.rs", "pub fn b() {}\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edits",
        serde_json::json!({
            "edits": [
                { "path": "src/lib.rs", "new_text": "pub fn a2() {}\n" }
            ],
            "also_check": [ "src/other.rs" ]
        }),
    )
    .await
    .expect("validation runs");
    assert!(!result.is_error);
    assert!(text_of(&result).contains("2 file(s) checked together: 0 error(s), 0 warning(s)"));
}

/// clangd judges a source against the header text that is open when it builds the source, and
/// asking about a source builds it. A header listed after its sources was opened too late: the
/// sources kept the old prototype's errors (#292). Its proposed text goes to the analyzer
/// first, and the report keeps the order the edits were given in.
#[tokio::test]
async fn code_validate_edits_opens_a_changed_header_before_the_sources_that_include_it() {
    let ws = workspace();
    write(&ws, "src/pricing.h", "int price(int qty);\n");
    write(
        &ws,
        "src/pricing.c",
        "#include \"pricing.h\"\nint price(int qty) { return qty * 80; }\n",
    );
    write(
        &ws,
        "src/main.c",
        "#include \"pricing.h\"\nint main(void) { return price(3); }\n",
    );
    commit(&ws);
    let opened: Arc<std::sync::Mutex<Vec<(String, String)>>> = Arc::default();
    let seen = Arc::clone(&opened);
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        // A file the session has already asked about is open with its disk text, and its
        // proposed text arrives as a change.
        "textDocument/didOpen" | "textDocument/didChange" => {
            let doc = &params["textDocument"];
            let uri = doc["uri"].as_str().unwrap_or_default();
            let name = uri.rsplit('/').next().unwrap_or_default().to_string();
            let text = doc["text"]
                .as_str()
                .or_else(|| params.pointer("/contentChanges/0/text")?.as_str())
                .unwrap_or_default()
                .to_string();
            seen.lock().unwrap().push((name, text));
            serde_json::Value::Null
        }
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edits",
        serde_json::json!({
            "edits": [
                { "path": "src/main.c",
                  "new_text": "#include \"pricing.h\"\nint main(void) { return price(3, 80); }\n" },
                { "path": "src/pricing.c",
                  "new_text": "#include \"pricing.h\"\nint price(int qty, int rate) { return qty * rate; }\n" },
                { "path": "src/pricing.h", "new_text": "int price(int qty, int rate);\n" }
            ]
        }),
    )
    .await
    .expect("validation runs");
    let text = text_of(&result);
    assert!(!result.is_error, "{text}");
    let proposed: Vec<String> = opened
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, text)| text.contains("rate"))
        .map(|(name, _)| name.clone())
        .collect();
    assert_eq!(
        proposed.first().map(String::as_str),
        Some("pricing.h"),
        "the header's proposed text is open before any source is: {proposed:?}"
    );
    let at = |file: &str| text.find(&format!("{file}: ")).expect(file);
    assert!(
        at("src/main.c") < at("src/pricing.c") && at("src/pricing.c") < at("src/pricing.h"),
        "{text}"
    );
}

/// The analyzer's "type annotations needed" on a new file's `#[derive(Deserialize)]` line stays
/// an error: a custom derive can produce a genuine E0282, so it is counted with a note pointing
/// at the compiler check (#1286, which replaced the #159 exemption).
#[tokio::test]
async fn a_derive_line_error_in_a_new_file_is_counted_with_a_note() {
    let ws = workspace();
    write(&ws, "src/lib.rs", "pub mod probe;\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/diagnostic" => serde_json::json!({ "kind": "full", "items": [
            { "severity": 1, "code": "E0282", "message": "type annotations needed",
              "range": { "start": { "line": 2, "character": 2 }, "end": { "line": 2, "character": 8 } } }
        ] }),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edits",
        serde_json::json!({
            "edits": [ {
                "path": "src/probe.rs",
                "new_text": "use serde::Deserialize;\n\n#[derive(Debug, Deserialize)]\npub struct Probe {\n    pub a: u32,\n}\n"
            } ]
        }),
    )
    .await
    .expect("validation runs");
    let text = text_of(&result);
    assert!(text.contains("src/probe.rs: 1 error(s)"), "{text}");
    assert!(
        text.contains("type annotations needed [E0282] (src/probe.rs:3:3)"),
        "{text}"
    );
    assert!(
        text.contains(
            "This diagnostic remains counted; an explicit compiler check can distinguish them."
        ),
        "{text}"
    );
}

// ---------------------------------------------------------------------------------------
// Refactors: rename, safe delete, assists, codemod.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn code_rename_writes_the_analyzers_edit_into_the_checkout() {
    let ws = workspace();
    let lib = write(&ws, "src/lib.rs", "pub fn old_name() {}\n");
    commit(&ws);
    let path = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "textDocument/rename" => {
            answers::whole_file(&path, "pub fn old_name() {}\n", "pub fn new_name() {}\n")
        }
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_rename",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8, "new_name": "new_name" }),
    )
    .await
    .expect("the rename runs");
    assert!(!result.is_error);
    assert!(
        text_of(&result).contains("renamed to `new_name`; 1 path(s)"),
        "{}",
        text_of(&result)
    );
    assert_eq!(
        std::fs::read_to_string(&lib).unwrap(),
        "pub fn new_name() {}\n"
    );
}

/// With `comments`, the old name follows the rename into the comments and the test names of the
/// file, in the same written change; without it, only the analyzer's edit is written (#174).
#[tokio::test]
async fn a_rename_with_comments_follows_the_old_name_into_prose_and_tests() {
    let ws = workspace();
    let before = "/// An `Order` is priced once.\npub struct Order;\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn order_is_priced() {\n        let _ = super::Order;\n    }\n}\n";
    let renamed = before
        .replace("pub struct Order;", "pub struct Trade;")
        .replace("super::Order", "super::Trade");
    let lib = write(&ws, "src/lib.rs", before);
    commit(&ws);
    let (path, renamed_text) = (lib.clone(), renamed.clone());
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "textDocument/rename" => answers::whole_file(&path, before, &renamed_text),
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_rename",
        serde_json::json!({ "path": "src/lib.rs", "line": 2, "character": 12, "new_name": "Trade", "comments": true }),
    )
    .await
    .expect("the rename runs");
    let text = text_of(&result);
    assert!(!result.is_error, "{text}");
    assert!(
        text.contains("in comments: 1 mention(s) of the old name replaced"),
        "{text}"
    );
    assert!(
        text.contains("test renamed: `order_is_priced` -> `trade_is_priced`"),
        "{text}"
    );
    assert_eq!(
        std::fs::read_to_string(&lib).unwrap(),
        "/// An `Trade` is priced once.\npub struct Trade;\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn trade_is_priced() {\n        let _ = super::Trade;\n    }\n}\n"
    );
}

/// `comments` renames inside block comments and leaves raw-string data byte for byte; asked
/// together with `accessors`, which does not update comments, it is refused unwritten (#1384).
#[tokio::test]
async fn a_rename_with_comments_reads_block_comments_and_raw_strings() {
    let ws = workspace();
    let before = "/* An Order,\n   priced once. */\npub struct Order;\npub const LINK: &str = r#\"<a href=\"//Order\">\"#;\n";
    let renamed = before.replace("pub struct Order;", "pub struct Trade;");
    let lib = write(&ws, "src/lib.rs", before);
    commit(&ws);
    let (path, renamed_text) = (lib.clone(), renamed.clone());
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "textDocument/rename" => answers::whole_file(&path, before, &renamed_text),
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;
    let both = execute_tool(
        remote,
        &ws.root(),
        "code_rename",
        serde_json::json!({ "path": "src/lib.rs", "line": 3, "character": 12, "new_name": "Trade", "comments": true, "accessors": true }),
    )
    .await
    .expect("the rename answers");
    assert!(both.is_error, "{}", text_of(&both));
    assert!(
        text_of(&both).contains("cannot be combined"),
        "{}",
        text_of(&both)
    );
    assert_eq!(std::fs::read_to_string(&lib).unwrap(), before);
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_rename",
        serde_json::json!({ "path": "src/lib.rs", "line": 3, "character": 12, "new_name": "Trade", "comments": true }),
    )
    .await
    .expect("the rename runs");
    assert!(!result.is_error, "{}", text_of(&result));
    assert_eq!(
        std::fs::read_to_string(&lib).unwrap(),
        "/* An Trade,\n   priced once. */\npub struct Trade;\npub const LINK: &str = r#\"<a href=\"//Order\">\"#;\n"
    );
}

/// A rename to a name already declared in the same scope is a second definition, not a
/// rename, and the analyzer computes it without complaint (#98). The result is checked before
/// it is written: refused with the error, and written only with `force`, which says so.
#[tokio::test]
async fn a_rename_that_does_not_compile_is_refused_unless_forced() {
    let ws = workspace();
    let before = "pub fn a() {}\npub fn b() {}\n";
    let lib = write(&ws, "src/lib.rs", before);
    commit(&ws);
    let path = lib.clone();
    // The first pull of each check is the file on disk, the second the proposal.
    let pulls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "textDocument/rename" => {
            answers::whole_file(&path, before, "pub fn a() {}\npub fn a() {}\n")
        }
        "textDocument/diagnostic"
            if pulls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                .is_multiple_of(2) =>
        {
            answers::no_diagnostics()
        }
        "textDocument/diagnostic" => {
            answers::error_at(2, 8, "E0428", "the name `a` is defined multiple times")
        }
        _ => serde_json::Value::Null,
    }))
    .await;

    let refused = execute_tool(
        remote,
        &ws.root(),
        "code_rename",
        serde_json::json!({ "path": "src/lib.rs", "line": 2, "character": 8, "new_name": "a" }),
    )
    .await
    .expect("the rename runs");
    let text = text_of(&refused);
    assert!(refused.is_error, "{text}");
    assert!(text.contains("refused") && text.contains("E0428"), "{text}");
    assert_eq!(
        std::fs::read_to_string(&lib).unwrap(),
        before,
        "nothing written"
    );

    let forced = execute_tool(
        remote,
        &ws.root(),
        "code_rename",
        serde_json::json!({ "path": "src/lib.rs", "line": 2, "character": 8, "new_name": "a", "force": true }),
    )
    .await
    .expect("the rename runs");
    let text = text_of(&forced);
    assert!(!forced.is_error, "{text}");
    assert!(
        text.contains("written with `force`") && text.contains("E0428"),
        "{text}"
    );
    assert_eq!(
        std::fs::read_to_string(&lib).unwrap(),
        "pub fn a() {}\npub fn a() {}\n"
    );

    // #1780: when post-rename validation cannot complete (e.g., sourcekit-lsp never publishes
    // diagnostics on the proposal), code_rename returns a structured diagnostic rather than
    // failing raw, and `force: true` still writes the rename.
    let swift_file = write(&ws, "Sources/App.swift", "func oldName() {}\n");
    let swift_path = swift_file.clone();
    let unvalidated_remote = scripted_gateway(Arc::new(move |method, _| match method {
        "textDocument/rename" => {
            answers::whole_file(&swift_path, "func oldName() {}\n", "func newName() {}\n")
        }
        "textDocument/diagnostic" => {
            answers::failure("timed out waiting for diagnostics on Sources/App.swift")
        }
        _ => serde_json::Value::Null,
    }))
    .await;
    let swift_refused = execute_tool(
        unvalidated_remote,
        &ws.root(),
        "code_rename",
        serde_json::json!({ "path": "Sources/App.swift", "line": 1, "character": 6, "new_name": "newName" }),
    )
    .await
    .expect("swift rename returns structured error on incomplete validation");
    let swift_refused_text = text_of(&swift_refused);
    assert!(swift_refused.is_error, "{swift_refused_text}");
    assert!(
        swift_refused_text.contains("post-rename validation could not complete")
            && swift_refused_text.contains("force: true"),
        "{swift_refused_text}"
    );
    assert_eq!(
        std::fs::read_to_string(&swift_file).unwrap(),
        "func oldName() {}\n"
    );

    let swift_forced = execute_tool(
        unvalidated_remote,
        &ws.root(),
        "code_rename",
        serde_json::json!({ "path": "Sources/App.swift", "line": 1, "character": 6, "new_name": "newName", "force": true }),
    )
    .await
    .expect("swift rename with force succeeds when validation is incomplete");
    let swift_forced_text = text_of(&swift_forced);
    assert!(!swift_forced.is_error, "{swift_forced_text}");
    assert!(
        swift_forced_text
            .contains("written with `force`, although post-rename validation could not complete"),
        "{swift_forced_text}"
    );
    assert_eq!(
        std::fs::read_to_string(&swift_file).unwrap(),
        "func newName() {}\n"
    );
}

#[tokio::test]
async fn code_rename_with_no_edits_is_reported() {
    let ws = workspace();
    write(&ws, "src/lib.rs", "pub fn old_name() {}\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/rename" => serde_json::Value::Null,
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_rename",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8, "new_name": "x" }),
    )
    .await
    .expect("the rename runs");
    assert!(result.is_error);
    assert_eq!(text_of(&result), "rename produced no edits");
}

#[tokio::test]
async fn code_safe_delete_removes_an_unreferenced_item() {
    let ws = workspace();
    let lib = write(&ws, "src/lib.rs", "pub fn unused() {}\n");
    commit(&ws);
    let path = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "prodCode/safeDelete" => answers::whole_file(&path, "pub fn unused() {}\n", ""),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_safe_delete",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
    )
    .await
    .expect("the delete runs");
    assert!(!result.is_error);
    assert!(
        text_of(&result).contains("deleted; 1 path(s)"),
        "{}",
        text_of(&result)
    );
    assert_eq!(std::fs::read_to_string(&lib).unwrap(), "");
}

const WITH_PRELUDE: &str = "fn g() -> std::prelude::v1::Option<u8> {\n    None\n}\n";

/// A file that already mentions the prelude path — in a comment, or code that spells it on
/// purpose — keeps those lines as they are; only the lines the assist wrote are shortened.
#[tokio::test]
async fn only_the_lines_an_assist_wrote_are_respelled() {
    let ws = workspace();
    let before = "// std::prelude::v1::Option is spelled out here on purpose\nfn g() {}\n";
    let lib = write(&ws, "src/lib.rs", before);
    commit(&ws);
    let path = lib.clone();
    let after =
        format!("// std::prelude::v1::Option is spelled out here on purpose\n{WITH_PRELUDE}");
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "prodCode/applyAssist" => answers::whole_file(&path, before, &after),
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_assist",
        serde_json::json!({ "path": "src/lib.rs", "line": 2, "character": 4, "id": "some_assist" }),
    )
    .await
    .expect("the assist runs");
    assert!(
        text_of(&result).contains("1 `std::prelude::v1::` path(s)"),
        "{}",
        text_of(&result)
    );
    assert_eq!(
        std::fs::read_to_string(&lib).unwrap(),
        "// std::prelude::v1::Option is spelled out here on purpose\nfn g() -> Option<u8> {\n    None\n}\n"
    );
}

/// On the lines the assist wrote, only the path in code is shortened: the same text inside a
/// moved string literal or a comment keeps its bytes, so the program prints what it printed
/// (#1400).
#[tokio::test]
async fn a_prelude_path_inside_a_literal_or_comment_is_not_respelled() {
    let ws = workspace();
    let before = "fn g() {}\n";
    let lib = write(&ws, "src/lib.rs", before);
    commit(&ws);
    let path = lib.clone();
    let after = "fn g() {}\nfn fun_name() -> std::prelude::v1::Option<u8> {\n    println!(\"std::prelude::v1::\"); // std::prelude::v1:: here\n    None\n}\n";
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "prodCode/applyAssist" => answers::whole_file(&path, before, after),
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_assist",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 4, "id": "extract_function" }),
    )
    .await
    .expect("the assist runs");
    assert!(
        text_of(&result).contains("1 `std::prelude::v1::` path(s)"),
        "{}",
        text_of(&result)
    );
    assert_eq!(
        std::fs::read_to_string(&lib).unwrap(),
        "fn g() {}\nfn fun_name() -> Option<u8> {\n    println!(\"std::prelude::v1::\"); // std::prelude::v1:: here\n    None\n}\n"
    );
}

/// An assist that spells a prelude item by its full path gets the name in scope instead, when the
/// analyzer accepts it (#97), and keeps rust-analyzer's spelling when it does not.
#[tokio::test]
async fn an_assists_prelude_path_is_shortened_only_when_the_analyzer_accepts_it() {
    for accepted in [true, false] {
        let ws = workspace();
        let lib = write(&ws, "src/lib.rs", "fn g() {}\n");
        commit(&ws);
        let path = lib.clone();
        let pulls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let remote = scripted_gateway(Arc::new(move |method, _| match method {
            "prodCode/applyAssist" => answers::whole_file(&path, "fn g() {}\n", WITH_PRELUDE),
            "textDocument/diagnostic"
                if accepted
                    || pulls
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                        .is_multiple_of(2) =>
            {
                answers::no_diagnostics()
            }
            "textDocument/diagnostic" => {
                answers::error_at(1, 11, "E0412", "cannot find type `Option` in this scope")
            }
            _ => serde_json::Value::Null,
        }))
        .await;
        let result = execute_tool(
            remote,
            &ws.root(),
            "code_assist",
            serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 4, "id": "some_assist" }),
        )
        .await
        .expect("the assist runs");
        let text = text_of(&result);
        let written = std::fs::read_to_string(&lib).unwrap();
        if accepted {
            assert_eq!(written, "fn g() -> Option<u8> {\n    None\n}\n");
            assert!(text.contains("1 `std::prelude::v1::` path(s)"), "{text}");
        } else {
            assert_eq!(written, WITH_PRELUDE, "the analyzer's spelling is kept");
            assert!(!text.contains("std::prelude"), "{text}");
        }
    }
}

#[tokio::test]
async fn code_assists_lists_actions_or_says_there_are_none() {
    let ws = workspace();
    write(&ws, "src/lib.rs", "pub fn a() { 1 + 1; }\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "prodCode/assists" => serde_json::json!([
            { "id": "extract_variable", "kind": "refactor.extract", "label": "Extract into variable" }
        ]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_assists",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 14 }),
    )
    .await
    .expect("the query runs");
    assert!(
        text_of(&result).contains("extract_variable [refactor.extract]: Extract into variable"),
        "{}",
        text_of(&result)
    );

    let empty_remote = scripted_gateway(Arc::new(|method, _| match method {
        "prodCode/assists" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let none = execute_tool(
        empty_remote,
        &ws.root(),
        "code_assists",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 14 }),
    )
    .await
    .expect("the query runs");
    assert!(text_of(&none).contains("no code actions at this position"));
}

#[tokio::test]
async fn code_assist_applies_the_chosen_action() {
    let ws = workspace();
    let lib = write(&ws, "src/lib.rs", "pub fn a() { 1 + 1; }\n");
    commit(&ws);
    let path = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "prodCode/applyAssist" => answers::whole_file(
            &path,
            "pub fn a() { 1 + 1; }\n",
            "pub fn a() { let x = 1 + 1; }\n",
        ),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_assist",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 14, "id": "extract_variable" }),
    )
    .await
    .expect("the assist runs");
    assert!(!result.is_error);
    assert!(
        text_of(&result).contains("applied `extract_variable`; 1 path(s)"),
        "{}",
        text_of(&result)
    );
    assert_eq!(
        std::fs::read_to_string(&lib).unwrap(),
        "pub fn a() { let x = 1 + 1; }\n"
    );
}

#[tokio::test]
async fn code_codemod_reports_no_match_and_applies_a_match() {
    let ws = workspace();
    let lib = write(
        &ws,
        "src/lib.rs",
        "fn a(x: Option<i32>) -> i32 {\n    x.unwrap()\n}\n",
    );
    commit(&ws);
    let path = lib.clone();
    let no_match_remote = scripted_gateway(Arc::new(|method, _| match method {
        "prodCode/structuralReplace" => serde_json::Value::Null,
        _ => serde_json::Value::Null,
    }))
    .await;
    let no_match = execute_tool(
        no_match_remote,
        &ws.root(),
        "code_codemod",
        serde_json::json!({ "rule": "$a.ok() ==>> $a.ok_or(())", "path": "src/lib.rs" }),
    )
    .await
    .expect("the rule runs");
    assert!(
        text_of(&no_match).contains("matches nothing"),
        "{}",
        text_of(&no_match)
    );

    let old = "fn a(x: Option<i32>) -> i32 {\n    x.unwrap()\n}\n";
    let new = "fn a(x: Option<i32>) -> i32 {\n    x.expect(\"invariant\")\n}\n";
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "prodCode/structuralReplace" => answers::whole_file(&path, old, new),
        _ => serde_json::Value::Null,
    }))
    .await;
    let applied = execute_tool(
        remote,
        &ws.root(),
        "code_codemod",
        serde_json::json!({ "rule": "$a.unwrap() ==>> $a.expect(\"invariant\")", "path": "src/lib.rs", "apply": true }),
    )
    .await
    .expect("the rule runs");
    let text = text_of(&applied);
    assert!(text.contains("changed line(s) in 1 file(s)"), "{text}");
    assert!(text.contains("[applied to 1 file(s)"), "{text}");
    assert_eq!(std::fs::read_to_string(&lib).unwrap(), new);
}

// ---------------------------------------------------------------------------------------
// The higher-level refactors that delegate to their own modules: schema rename, change
// signature, generate fixture. The fixtures mirror the module-level tests in
// `tests/orchestration.rs`; here they are driven through `execute_tool`.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn code_schema_rename_renames_a_field_and_reports_clean() {
    let ws = workspace();
    write(
        &ws,
        "Cargo.toml",
        "[package]\nname = \"t\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    let lib = write(
        &ws,
        "src/lib.rs",
        "pub struct Order {\n    pub order_id: String,\n}\n",
    );
    commit(&ws);
    let path = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "textDocument/rename" => answers::whole_file(
            &path,
            "pub struct Order {\n    pub order_id: String,\n}\n",
            "pub struct Order {\n    pub trade_id: String,\n}\n",
        ),
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_schema_rename",
        serde_json::json!({ "field": "order_id", "to": "trade_id" }),
    )
    .await
    .expect("the rename runs");
    assert!(!result.is_error);
    let text = text_of(&result);
    assert!(text.contains("`order_id` → `trade_id`"), "{text}");
    assert!(
        !text.contains("[applied"),
        "a dry run says nothing about applying"
    );
    assert_eq!(
        std::fs::read_to_string(&lib).unwrap(),
        "pub struct Order {\n    pub order_id: String,\n}\n",
        "a dry run writes nothing"
    );
}

#[tokio::test]
async fn code_schema_rename_emits_workspace_edit_when_requested() {
    let ws = workspace();
    write(
        &ws,
        "Cargo.toml",
        "[package]\nname = \"t\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    let lib = write(
        &ws,
        "src/lib.rs",
        "pub struct Order {\n    pub order_id: String,\n}\n",
    );
    commit(&ws);
    let path = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "textDocument/rename" => answers::whole_file(
            &path,
            "pub struct Order {\n    pub order_id: String,\n}\n",
            "pub struct Order {\n    pub trade_id: String,\n}\n",
        ),
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_schema_rename",
        serde_json::json!({ "field": "order_id", "to": "trade_id", "workspace_edit": true }),
    )
    .await
    .expect("the rename runs");
    assert!(!result.is_error);
    let text = text_of(&result);
    let parsed: serde_json::Value = serde_json::from_str(&text).expect("valid json");
    let changes = parsed
        .get("documentChanges")
        .and_then(|c| c.as_array())
        .expect("documentChanges array");
    assert_eq!(changes.len(), 1);
    assert_eq!(
        changes[0]["edits"][0]["newText"],
        "pub struct Order {\n    pub trade_id: String,\n}\n"
    );
}

#[tokio::test]
async fn code_change_signature_reorders_parameters_and_call_sites() {
    let ws = workspace();
    write(
        &ws,
        "Cargo.toml",
        "[package]\nname = \"t\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    let source = "pub fn join(a: &str, b: &str) -> String {\n    format!(\"{a}{b}\")\n}\n\npub fn use_it() -> String {\n    join(\"x\", \"y\")\n}\n";
    let lib = write(&ws, "src/lib.rs", source);
    commit(&ws);
    let path = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "prodCode/structuralReplace" => answers::whole_file(
            &path,
            source,
            "pub fn join(a: &str, b: &str) -> String {\n    format!(\"{a}{b}\")\n}\n\npub fn use_it() -> String {\n    join(\"y\", \"x\")\n}\n",
        ),
        "textDocument/references" => serde_json::json!([
            { "uri": format!("file://{}", path.display()),
              "range": { "start": { "line": 5, "character": 4 }, "end": { "line": 5, "character": 8 } } }
        ]),
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_change_signature",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8, "params": ["b", "a"] }),
    )
    .await
    .expect("the change runs");
    assert!(!result.is_error);
    let text = text_of(&result);
    assert!(text.contains("- now: (b: &str, a: &str)"), "{text}");
    assert!(text.contains("join(\"y\", \"x\")"), "{text}");
}

#[tokio::test]
async fn code_change_signature_rejects_cargo_compile_verification_for_typescript() {
    let ws = workspace();
    write(
        &ws,
        "Cargo.toml",
        "[package]\nname = \"t\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    let source = "export function join(a: string, b: string) { return a + b; }\n";
    let file = write(&ws, "src/api.ts", source);
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|_, _| serde_json::Value::Null)).await;

    let error = execute_tool(
        remote,
        &ws.root(),
        "code_change_signature",
        serde_json::json!({
            "path": "src/api.ts",
            "line": 1,
            "character": 17,
            "params": ["b", "a"],
            "verify": "compile",
            "apply": true
        }),
    )
    .await
    .unwrap_err();

    assert!(
        format!("{error:#}").contains("supported only for Rust"),
        "{error:#}"
    );
    assert_eq!(std::fs::read_to_string(file).unwrap(), source);
}

#[tokio::test]
async fn code_inline_parameter_rejects_cargo_compile_verification_for_typescript() {
    let ws = workspace();
    write(
        &ws,
        "Cargo.toml",
        "[package]\nname = \"t\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    let source =
        "export function clamp(value: number, max: number) { return Math.min(value, max); }\n";
    let file = write(&ws, "src/math.ts", source);
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|_, _| serde_json::Value::Null)).await;

    let error = execute_tool(
        remote,
        &ws.root(),
        "code_inline_parameter",
        serde_json::json!({
            "path": "src/math.ts",
            "line": 1,
            "character": 32,
            "function": "clamp",
            "parameter": "max",
            "verify": "compile",
            "apply": true
        }),
    )
    .await
    .unwrap_err();

    assert!(format!("{error:#}").contains("only supported for Rust"));
    assert_eq!(std::fs::read_to_string(file).unwrap(), source);
}

#[tokio::test]
async fn code_generate_fixture_builds_and_verifies_a_value() {
    let ws = workspace();
    write(
        &ws,
        "Cargo.toml",
        "[package]\nname = \"t\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    let source = "pub struct Config {\n    pub name: String,\n    pub retries: u32,\n}\n";
    let lib = write(&ws, "src/lib.rs", source);
    commit(&ws);
    let path = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "workspace/symbol" => serde_json::json!([
            { "name": "Config", "kind": 23,
              "location": { "uri": format!("file://{}", path.display()),
                            "range": { "start": { "line": 0, "character": 11 },
                                       "end": { "line": 0, "character": 17 } } } }
        ]),
        "textDocument/documentSymbol" => serde_json::json!([
            { "name": "Config", "kind": 23,
              "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 3, "character": 1 } },
              "selectionRange": { "start": { "line": 0, "character": 11 }, "end": { "line": 0, "character": 17 } } }
        ]),
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_generate_fixture",
        serde_json::json!({ "symbol": "Config" }),
    )
    .await
    .expect("the fixture is built");
    assert!(!result.is_error);
    assert!(
        text_of(&result).contains("the analyzer accepts it: 0 errors"),
        "{}",
        text_of(&result)
    );
}

#[tokio::test]
async fn code_slice_returns_the_seed_declaration_at_depth_zero() {
    let ws = workspace();
    write(
        &ws,
        "Cargo.toml",
        "[package]\nname = \"t\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(&ws, "src/lib.rs", "fn compute() -> i32 {\n    1\n}\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/documentSymbol" => {
            serde_json::json!([answers::document_symbol("compute", 12, 1, 3, 4)])
        }
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_slice",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "depth": 0 }),
    )
    .await
    .expect("the slice runs");
    let text = text_of(&result);
    assert!(text.contains("slice of `compute`: 1 item(s)"), "{text}");
}

#[tokio::test]
async fn code_dead_code_finds_an_unreferenced_function() {
    let ws = workspace();
    write(
        &ws,
        "Cargo.toml",
        "[package]\nname = \"t\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(&ws, "src/lib.rs", "fn helper() -> i32 {\n    1\n}\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/documentSymbol" => {
            serde_json::json!([answers::document_symbol("helper", 12, 1, 3, 4)])
        }
        "textDocument/references" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(remote, &ws.root(), "code_dead_code", serde_json::json!({}))
        .await
        .expect("the scan runs");
    let text = text_of(&result);
    assert!(text.contains("1 unreferenced"), "{text}");
    assert!(text.contains("function helper"), "{text}");
}

#[tokio::test]
async fn code_dead_code_scans_only_the_given_path_and_names_an_empty_one() {
    // `path` was not a parameter: a scan of one directory silently ran over the whole checkout
    // (#2114).
    let ws = workspace();
    write(
        &ws,
        "Cargo.toml",
        "[package]\nname = \"t\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(
        &ws,
        "src/lib.rs",
        "mod engine;\nfn helper() -> i32 {\n    1\n}\n",
    );
    write(&ws, "src/engine/mod.rs", "fn idle() {}\n");
    write(&ws, "docs/notes.md", "notes\n");
    commit(&ws);
    let asked: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let seen = asked.clone();
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "textDocument/documentSymbol" => {
            let uri = params
                .pointer("/textDocument/uri")
                .and_then(|u| u.as_str())
                .unwrap_or_default()
                .to_string();
            seen.lock().unwrap().push(uri);
            serde_json::json!([answers::document_symbol("idle", 12, 1, 1, 4)])
        }
        "textDocument/references" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;
    for path in ["src/engine", "src/engine/mod.rs"] {
        asked.lock().unwrap().clear();
        let result = execute_tool(
            remote,
            &ws.root(),
            "code_dead_code",
            serde_json::json!({ "path": path }),
        )
        .await
        .expect("the scan runs");
        let text = text_of(&result);
        assert!(text.contains("1 file(s)"), "{path}: {text}");
        assert!(text.contains("function idle"), "{path}: {text}");
        let asked = asked.lock().unwrap().clone();
        assert!(
            asked.len() == 1 && asked[0].ends_with("src/engine/mod.rs"),
            "{path}: {asked:?}"
        );
    }
    let error = execute_tool(
        remote,
        &ws.root(),
        "code_dead_code",
        serde_json::json!({ "path": "docs" }),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("no rust source file to scan under `docs`"),
        "{error}"
    );
}

#[tokio::test]
async fn code_dead_code_with_reachability_detects_dead_cycle() {
    let ws = workspace();
    write(
        &ws,
        "Cargo.toml",
        "[package]\nname = \"t\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    let lib = write(
        &ws,
        "src/lib.rs",
        "fn cycle_a() {\n    cycle_b();\n}\n\nfn cycle_b() {\n    cycle_a();\n}\n",
    );
    commit(&ws);
    let lib_p = std::fs::canonicalize(&lib).unwrap();
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "textDocument/documentSymbol" => serde_json::json!([
            answers::document_symbol("cycle_a", 12, 1, 3, 4),
            answers::document_symbol("cycle_b", 12, 5, 7, 4)
        ]),
        "textDocument/references" => {
            let line = params
                .pointer("/position/line")
                .and_then(|l| l.as_u64())
                .unwrap_or(u64::MAX);
            if line == 0 {
                // cycle_a referenced by cycle_b at line 6
                answers::locations(&lib_p, &[(6, 5)])
            } else {
                // cycle_b referenced by cycle_a at line 2
                answers::locations(&lib_p, &[(2, 5)])
            }
        }
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_dead_code",
        serde_json::json!({ "reachability": true }),
    )
    .await
    .expect("the scan runs");
    let text = text_of(&result);
    assert!(text.contains("whole-program reachability scan"), "{text}");
    assert!(text.contains("cycle detected"), "{text}");
    assert!(text.contains("cycle_a"), "{text}");
    assert!(text.contains("cycle_b"), "{text}");
}

#[tokio::test]
async fn code_impact_attributes_a_changed_line_to_its_function() {
    let ws = rust_workspace("pub fn a() -> i32 {\n    1\n}\n");
    let lib = write(&ws, "src/lib.rs", "pub fn a() -> i32 {\n    10\n}\n");
    let uri = format!("file://{}", std::fs::canonicalize(&lib).unwrap().display());
    // `a` has a call-hierarchy item and nothing calls it: "no test reaches it" is established,
    // not assumed from an analyzer that had nothing to say (#434).
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "textDocument/documentSymbol" => {
            serde_json::json!([answers::document_symbol("a", 12, 1, 3, 8)])
        }
        "textDocument/prepareCallHierarchy" => serde_json::json!([{ "name": "a", "uri": uri }]),
        "callHierarchy/incomingCalls" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_impact",
        serde_json::json!({ "depth": 0 }),
    )
    .await
    .expect("the analysis runs");
    let text = text_of(&result);
    assert!(
        text.contains("1 changed file(s), 1 changed function(s)"),
        "{text}"
    );
    assert!(text.contains("changed functions:"), "{text}");
    assert!(text.contains("• a"), "{text}");
    assert!(
        text.contains("affected tests: none reach the changed functions"),
        "{text}"
    );
}

/// A Python server that has just started answers the call hierarchy with nothing for a while.
/// `impact` asks again before it believes "no callers", and the caller is found once the server
/// has read the project (#202).
#[tokio::test]
async fn code_impact_asks_a_cold_server_again_before_it_reports_no_callers() {
    let ws = workspace();
    write(&ws, "pyproject.toml", "[project]\nname = \"shop\"\n");
    let pricing = write(&ws, "shop/pricing.py", "def price(x):\n    return x\n");
    let checks = write(
        &ws,
        "checks/check_price.py",
        "from shop.pricing import price\n\n\ndef test_doubles():\n    assert price(2) == 2\n",
    );
    commit(&ws);
    write(&ws, "shop/pricing.py", "def price(x):\n    return x * 1\n");
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = asked.clone();
    let (p, c) = (
        format!("file://{}", pricing.display()),
        format!("file://{}", checks.display()),
    );
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "textDocument/documentSymbol" => {
            serde_json::json!([answers::document_symbol("price", 12, 1, 2, 5)])
        }
        "textDocument/prepareCallHierarchy" => serde_json::json!([{ "name": "price", "uri": p,
            "selectionRange": { "start": { "line": 0, "character": 4 }, "end": { "line": 0, "character": 9 } } }]),
        "callHierarchy/incomingCalls" => {
            if counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 2 {
                serde_json::json!([])
            } else {
                serde_json::json!([{ "from": { "name": "test_doubles", "uri": c,
                    "selectionRange": { "start": { "line": 3, "character": 4 }, "end": { "line": 3, "character": 16 } } },
                    "fromRanges": [ { "start": { "line": 4, "character": 11 }, "end": { "line": 4, "character": 16 } } ] }])
            }
        }
        _ => serde_json::Value::Null,
    }))
    .await;
    let text = text_of(
        &execute_tool(remote, &ws.root(), "code_impact", serde_json::json!({}))
            .await
            .expect("the analysis runs"),
    );
    // `checks/check_price.py` is not a test file by pytest's naming, so the caller is a caller.
    assert!(text.contains("1 caller(s)"), "{text}");
    assert!(
        text.contains("test_doubles  checks/check_price.py:4:5"),
        "{text}"
    );
    assert!(
        asked.load(std::sync::atomic::Ordering::SeqCst) >= 3,
        "the empty answers were asked again"
    );
}

// ---------------------------------------------------------------------------------------
// Tools that speak the exec / search / shadow-run / status / read-file wire messages.
// ---------------------------------------------------------------------------------------

#[tokio::test]
async fn code_exec_reports_the_exit_status_and_output_tail() {
    let ws = rust_workspace("pub fn a() {}\n");
    let ok_remote = mock_gateway(Script {
        exec_stdout: b"hello from the gateway\n".to_vec(),
        exec_exit: Some(0),
        ..Script::default()
    })
    .await;
    let ok = execute_tool(
        ok_remote,
        &ws.root(),
        "code_exec",
        serde_json::json!({ "argv": ["echo", "hi"] }),
    )
    .await
    .expect("exec runs");
    assert!(!ok.is_error);
    let text = text_of(&ok);
    assert!(text.contains("$ echo hi"), "{text}");
    assert!(text.contains("exit code 0"), "{text}");
    assert!(text.contains("hello from the gateway"), "{text}");

    let fail_remote = mock_gateway(Script {
        exec_stderr: b"boom\n".to_vec(),
        exec_exit: Some(1),
        ..Script::default()
    })
    .await;
    let failed = execute_tool(
        fail_remote,
        &ws.root(),
        "code_exec",
        serde_json::json!({ "argv": ["false"] }),
    )
    .await
    .expect("exec runs");
    assert!(!failed.is_error);
    assert!(text_of(&failed).contains("exit code 1"));
    assert!(text_of(&failed).contains("boom"));

    let signal_remote = mock_gateway(Script {
        exec_stderr: b"killed\n".to_vec(),
        exec_exit: None,
        ..Script::default()
    })
    .await;
    let signal_res = execute_tool(
        signal_remote,
        &ws.root(),
        "code_exec",
        serde_json::json!({ "argv": ["killme"] }),
    )
    .await
    .expect("exec runs");
    assert!(signal_res.is_error);
    assert!(text_of(&signal_res).contains("killed by signal"));
}

#[tokio::test]
async fn code_exec_does_not_block_navigation_and_writes_back_changes() {
    let ws = rust_workspace("pub fn before() {}\n");
    let lib = ws.path("src/lib.rs");
    let lib_for_lsp = lib.clone();
    let lsp: Answer = Arc::new(move |method, _| match method {
        "textDocument/definition" => answers::locations(&lib_for_lsp, &[(1, 8)]),
        "textDocument/references" => answers::locations(&lib_for_lsp, &[(1, 8)]),
        _ => serde_json::Value::Null,
    });
    let changed = "pub fn after() {}\n";
    let live_gateway = std::env::var("PROD_CODE_ISSUE1689_GATEWAY").ok();
    let live = live_gateway.is_some();
    let exec_started = Arc::new(tokio::sync::Notify::new());
    let remote = if let Some(address) = live_gateway {
        address.parse().expect("the live gateway address is valid")
    } else {
        mock_gateway(Script {
            lsp,
            exec_delay: std::time::Duration::from_millis(1200),
            exec_started: Arc::clone(&exec_started),
            exec_changes: vec![prod_code_protocol::FileDelta {
                relative_path: "src/lib.rs".to_string(),
                content: Some(changed.as_bytes().to_vec()),
                is_executable: false,
            }],
            ..Script::default()
        })
        .await
    };
    let warm = execute_tool(
        remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
    )
    .await
    .expect("the analyzer can warm the fixture before the command starts");
    assert!(!warm.is_error, "{}", text_of(&warm));
    let exec_root = ws.root();
    let argv = if live {
        vec![
            "sh".to_string(),
            "-c".to_string(),
            "sleep 3; printf 'pub fn after() {}\\n' > src/lib.rs".to_string(),
        ]
    } else {
        vec!["sleep".to_string(), "1".to_string()]
    };
    let exec_task = tokio::spawn(async move {
        execute_tool(
            remote,
            &exec_root,
            "code_exec",
            serde_json::json!({ "argv": argv }),
        )
        .await
    });
    if live {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    } else {
        exec_started.notified().await;
    }
    assert!(
        !exec_task.is_finished(),
        "the command should still be active"
    );

    let started = std::time::Instant::now();
    let definition = execute_tool(
        remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
    )
    .await
    .expect("the reader completes while the command is running");
    let references = execute_tool(
        remote,
        &ws.root(),
        "code_references",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
    )
    .await
    .expect("references complete while the command is running");
    let definition_elapsed = started.elapsed();
    let exec = exec_task
        .await
        .expect("the command task joins")
        .expect("the command returns normally");
    let max_navigation_wait = if live {
        std::time::Duration::from_secs(2)
    } else {
        std::time::Duration::from_millis(600)
    };

    assert!(
        definition_elapsed < max_navigation_wait,
        "definition took {definition_elapsed:?} while code_exec was active"
    );
    assert!(!exec.is_error, "{}", text_of(&exec));
    assert!(!definition.is_error, "{}", text_of(&definition));
    assert!(!references.is_error, "{}", text_of(&references));
    assert!(
        text_of(&definition).contains("src/lib.rs:1:8"),
        "{}",
        text_of(&definition)
    );
    assert_eq!(ws.read("src/lib.rs"), changed);
}
#[tokio::test]
async fn code_grep_single_file_searches_locally_before_remote_exec() {
    let rg = std::process::Command::new("rg").arg("--version").output();
    assert!(
        rg.is_ok_and(|output| output.status.success()),
        "ripgrep is available on the build node"
    );
    let ws = workspace();
    write(&ws, "src/lib.rs", "pub fn present() {}\n");
    commit(&ws);
    let exec_started = Arc::new(tokio::sync::Notify::new());
    let remote = mock_gateway(Script {
        exec_delay: std::time::Duration::from_secs(2),
        exec_started: Arc::clone(&exec_started),
        ..Script::default()
    })
    .await;

    let started = std::time::Instant::now();
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_grep",
        serde_json::json!({
            "pattern": "absent-canary-token",
            "path": "src/lib.rs",
            "fixed_strings": true
        }),
    )
    .await
    .expect("single-file grep succeeds");
    let elapsed = started.elapsed();

    assert!(!result.is_error, "{}", text_of(&result));
    assert!(text_of(&result).contains("No matches found"));
    assert!(
        elapsed < std::time::Duration::from_secs(1),
        "single-file grep took {elapsed:?}"
    );
    let matches = execute_tool(
        remote,
        &ws.root(),
        "code_grep",
        serde_json::json!({
            "pattern": "present",
            "path": "src/lib.rs",
            "fixed_strings": true
        }),
    )
    .await
    .expect("single-file grep returns matches");
    assert!(!matches.is_error, "{}", text_of(&matches));
    assert!(
        text_of(&matches).contains("src/lib.rs:1:"),
        "{}",
        text_of(&matches)
    );
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(50),
            exec_started.notified()
        )
        .await
        .is_err(),
        "a local single-file search should not start a remote exec"
    );
}

#[tokio::test]
async fn code_grep_directory_searches_locally_before_remote_exec() {
    let rg = std::process::Command::new("rg").arg("--version").output();
    assert!(
        rg.is_ok_and(|output| output.status.success()),
        "ripgrep is available on the build node"
    );
    let ws = workspace();
    write(
        &ws,
        "crates/prod-code-mcp/tests/validate_diff_proposal.rs",
        "// proof verified clean\n// proof verified clean\n// proof verified clean\n",
    );
    commit(&ws);
    let remote_output = std::process::Command::new("rg")
        .args([
            "--json",
            "--fixed-strings",
            "proof verified clean",
            "crates/prod-code-mcp",
        ])
        .current_dir(ws.root())
        .output()
        .expect("the remote-search fixture output is generated");
    assert!(remote_output.status.success());
    let exec_started = Arc::new(tokio::sync::Notify::new());
    let remote = mock_gateway(Script {
        exec_stdout: remote_output.stdout,
        exec_exit: Some(0),
        exec_delay: std::time::Duration::from_secs(2),
        exec_started: Arc::clone(&exec_started),
        ..Script::default()
    })
    .await;

    let started = std::time::Instant::now();
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_grep",
        serde_json::json!({
            "pattern": "proof verified clean",
            "path": "crates/prod-code-mcp",
            "fixed_strings": true
        }),
    )
    .await
    .expect("directory grep succeeds");
    let elapsed = started.elapsed();
    let text = text_of(&result);

    assert!(!result.is_error, "{text}");
    assert_eq!(
        text.matches("validate_diff_proposal.rs:").count(),
        3,
        "{text}"
    );
    assert!(
        elapsed < std::time::Duration::from_secs(1),
        "directory grep took {elapsed:?}"
    );
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(50),
            exec_started.notified()
        )
        .await
        .is_err(),
        "a local directory search should not start a remote exec"
    );
}

#[tokio::test]
async fn code_grep_rejects_paths_outside_the_workspace() {
    let ws = workspace();
    commit(&ws);
    let outside_dir = tempfile::tempdir_in(ws.root().parent().expect("workspace parent"))
        .expect("outside directory is created beside the workspace");
    let outside_file = outside_dir.path().join("secret.txt");
    std::fs::write(&outside_file, "outside-canary-token\n").expect("outside file is written");
    let outside_dir_name = outside_dir
        .path()
        .file_name()
        .expect("temporary directory has a name")
        .to_string_lossy();
    let traversal = format!("../{outside_dir_name}/secret.txt");
    let outside = outside_file.to_string_lossy().into_owned();

    // A path that leaves the workspace through `..` is refused here: a node that would run
    // the search (exit 0) is never asked. An absolute path outside the workspace is the
    // node's to judge (#2021), and its guard refuses it: 65 for a path outside its source
    // locations, 64 for one it does not have.
    for (path, node_exit) in [(traversal, 0), (outside.clone(), 65), (outside, 64)] {
        let remote = mock_gateway(Script {
            exec_exit: Some(node_exit),
            ..Script::default()
        })
        .await;
        let error = execute_tool(
            remote,
            &ws.root(),
            "code_grep",
            serde_json::json!({ "pattern": "outside-canary-token", "path": path }),
        )
        .await
        .expect_err("outside paths are refused before searching");
        assert!(
            error.to_string().contains("outside the workspace"),
            "{error}"
        );
    }
}

#[tokio::test]
async fn code_coverage_runs_on_the_remote_with_llvm_tools_toolchain() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"coverage-fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "#[cfg(test)] mod tests { #[test] fn covered() { assert!(true); } }\n",
        ),
    ]);
    ws.commit();
    let (remote, seen_env) = match std::env::var("PROD_CODE_COVERAGE_GATEWAY") {
        Ok(address) => (
            address.parse().expect("the live gateway address is valid"),
            None,
        ),
        Err(_) => {
            let script = Script {
                exec_stdout: b"test result: ok. 1 passed; 0 failed\n".to_vec(),
                exec_exit: Some(0),
                exec_changes: vec![prod_code_protocol::FileDelta {
                    relative_path: "src/lib.rs".to_string(),
                    content: Some(b"pub fn remote_change() {}\n".to_vec()),
                    is_executable: false,
                }],
                ..Script::default()
            };
            let seen_env = script.exec_env.clone();
            (mock_gateway(script).await, Some(seen_env))
        }
    };
    assert!(
        prod_code_mcp::tools::list_tools()
            .iter()
            .any(|tool| tool.name == "code_coverage"),
        "code_coverage should be publicly advertised"
    );
    let exec_schema = prod_code_mcp::tools::list_tools()
        .into_iter()
        .find(|tool| tool.name == "code_exec")
        .expect("code_exec is advertised");
    assert!(exec_schema.input_schema["properties"]["env"].is_object());
    let result = execute_tool(remote, &ws.root(), "code_coverage", serde_json::json!({}))
        .await
        .expect("coverage tool runs remotely");
    assert!(!result.is_error);
    let text = text_of(&result);
    assert!(
        text.contains("$ cargo llvm-cov --no-report --lib"),
        "{text}"
    );
    assert!(text.contains("1 passed; 0 failed"), "{text}");
    assert_eq!(
        std::fs::read_to_string(ws.root().join("src/lib.rs"))
            .expect("local source remains readable"),
        "#[cfg(test)] mod tests { #[test] fn covered() { assert!(true); } }\n",
        "read-only coverage must not write remote files back to the workspace"
    );
    if let Some(seen_env) = seen_env {
        assert!(
            seen_env
                .lock()
                .unwrap()
                .iter()
                .any(|(key, value)| { key == "RUSTUP_TOOLCHAIN" && value == "1.97.1" })
        );
    }
}

fn coverage_workspace(settings: &str) -> Workspace {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"coverage-fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("src/lib.rs", "pub fn covered() {}\n"),
        ("prod-code.toml", settings),
    ]);
    ws.commit();
    ws
}

#[tokio::test]
async fn code_coverage_is_refused_under_the_mitts_runner_and_sends_nothing() {
    let ws = coverage_workspace("[rust]\nrunner = \"mitts\"\n");
    let script = Script {
        exec_stdout: b"must not be run\n".to_vec(),
        ..Script::default()
    };
    let (env, probes, syncs, roots) = (
        script.exec_env.clone(),
        script.sync_probe_requests.clone(),
        script.sync_requests.clone(),
        script.workspace_roots.clone(),
    );
    let remote = mock_gateway(script).await;
    for args in [
        serde_json::json!({}),
        serde_json::json!({ "workspace": true }),
        serde_json::json!({ "package": "coverage-fixture", "args": ["--no-report", "--lib"] }),
    ] {
        let error = execute_tool(remote, &ws.root(), "code_coverage", args)
            .await
            .expect_err("coverage is refused under Mitts");
        let text = format!("{error:#}");
        assert!(text.contains("[rust] runner = \"cargo\""), "{text}");
        assert!(!text.contains("[commands.rust]"), "{text}");
        assert!(!text.contains("$ "), "no command ran: {text}");
    }
    assert!(
        env.lock().unwrap().is_empty(),
        "no command reached the node"
    );
    assert!(probes.lock().unwrap().is_empty(), "nothing was synced");
    assert!(syncs.lock().unwrap().is_empty(), "nothing was synced");
    assert!(
        roots.lock().unwrap().is_empty(),
        "the node was not contacted"
    );
}

#[tokio::test]
async fn code_coverage_names_a_wrong_runner_instead_of_running() {
    let ws = coverage_workspace("[rust]\nrunner = \"mits\"\n");
    let script = Script::default();
    let env = script.exec_env.clone();
    let remote = mock_gateway(script).await;
    let error = execute_tool(remote, &ws.root(), "code_coverage", serde_json::json!({}))
        .await
        .expect_err("a runner that is not one is refused");
    assert!(
        format!("{error:#}").contains("\"mits\" is not a runner"),
        "{error:#}"
    );
    assert!(
        env.lock().unwrap().is_empty(),
        "no command reached the node"
    );
}

#[tokio::test]
async fn code_coverage_runs_cargo_when_the_project_selects_the_cargo_runner() {
    let ws = coverage_workspace("[rust]\nrunner = \"cargo\"\n");
    let script = Script {
        exec_stdout: b"test result: ok. 1 passed; 0 failed\n".to_vec(),
        ..Script::default()
    };
    let env = script.exec_env.clone();
    let remote = mock_gateway(script).await;
    let result = execute_tool(remote, &ws.root(), "code_coverage", serde_json::json!({}))
        .await
        .expect("coverage runs under Cargo");
    assert!(!result.is_error);
    let text = text_of(&result);
    assert!(
        text.contains("$ cargo llvm-cov --no-report --lib"),
        "{text}"
    );
    assert!(!text.contains("mitts"), "{text}");
    assert!(
        env.lock()
            .unwrap()
            .iter()
            .any(|(key, value)| key == "RUSTUP_TOOLCHAIN" && value == "1.97.1")
    );
}

#[tokio::test]
async fn code_exec_rejects_nonexistent_or_outside_cwd() {
    let ws = rust_workspace("pub fn a() {}\n");
    let remote = mock_gateway(Script::default()).await;
    let err = execute_tool(
        remote,
        &ws.root(),
        "code_exec",
        serde_json::json!({ "argv": ["pwd"], "cwd": "nonexistent_sub_dir" }),
    )
    .await
    .expect_err("nonexistent cwd must fail");
    assert!(format!("{err:#}").contains("does not exist"));

    let err2 = execute_tool(
        remote,
        &ws.root(),
        "code_exec",
        serde_json::json!({ "argv": ["pwd"], "cwd": "/tmp" }),
    )
    .await
    .expect_err("outside cwd must fail");
    assert!(format!("{err2:#}").contains("outside workspace root"));
}

#[tokio::test]
async fn code_exec_accepts_dot_and_workspace_root_cwd() {
    let ws = rust_workspace("pub fn a() {}\n");
    let remote = mock_gateway(Script {
        exec_stdout: b"ok\n".to_vec(),
        exec_exit: Some(0),
        ..Script::default()
    })
    .await;
    let res_dot = execute_tool(
        remote,
        &ws.root(),
        "code_exec",
        serde_json::json!({ "argv": ["echo", "test"], "cwd": "." }),
    )
    .await
    .expect("cwd '.' must succeed");
    assert!(!res_dot.is_error);

    let res_root = execute_tool(
        remote,
        &ws.root(),
        "code_exec",
        serde_json::json!({ "argv": ["echo", "test"], "cwd": ws.root().to_str().unwrap() }),
    )
    .await
    .expect("cwd workspace root must succeed");
    assert!(!res_root.is_error);
}

#[tokio::test]
async fn code_exec_rejects_nested_worktree_cwd() {
    let ws = rust_workspace("pub fn a() {}\n");
    let wt_dir = ws.root().join("review-worktrees/pr50");
    std::fs::create_dir_all(&wt_dir).unwrap();
    std::fs::write(wt_dir.join(".git"), "gitdir: /tmp/mock-gitdir\n").unwrap();

    let remote = mock_gateway(Script::default()).await;
    let err = execute_tool(
        remote,
        &ws.root(),
        "code_exec",
        serde_json::json!({ "argv": ["pwd"], "cwd": "review-worktrees/pr50" }),
    )
    .await
    .expect_err("nested worktree must be rejected");
    assert!(
        format!("{err:#}").contains("nested Git worktree"),
        "{err:#}"
    );
}

#[tokio::test]
async fn code_check_reports_ok_with_no_diagnostics() {
    let ws = rust_workspace("pub fn a() -> i32 {\n    1\n}\n");
    let remote = mock_gateway(Script {
        exec_exit: Some(0),
        ..Script::default()
    })
    .await;
    let result = execute_tool(remote, &ws.root(), "code_check", serde_json::json!({}))
        .await
        .expect("check runs");
    assert!(!result.is_error);
    assert!(
        text_of(&result).contains("rust check: OK"),
        "{}",
        text_of(&result)
    );
}

#[tokio::test]
async fn code_lint_reports_a_warning_diagnostic_and_fails_on_nonzero_exit() {
    let ws = rust_workspace("fn helper() {}\n");
    let stdout = "{\"reason\":\"compiler-message\",\"message\":{\"level\":\"warning\",\"message\":\"unused function\",\"code\":{\"code\":\"dead_code\"},\"spans\":[{\"is_primary\":true,\"file_name\":\"src/lib.rs\",\"line_start\":3,\"column_start\":1}]}}\n";
    let remote = mock_gateway(Script {
        exec_stdout: stdout.as_bytes().to_vec(),
        exec_exit: Some(1),
        ..Script::default()
    })
    .await;
    let result = execute_tool(remote, &ws.root(), "code_lint", serde_json::json!({}))
        .await
        .expect("lint runs");
    assert!(result.is_error);
    let text = text_of(&result);
    assert!(text.contains("[dead_code]"), "{text}");
    assert!(text.contains("unused function"), "{text}");
    assert!(text.contains("src/lib.rs:3:1"), "{text}");
}

#[tokio::test]
async fn code_test_parses_cargo_test_output() {
    let ws = rust_workspace("pub fn a() -> i32 {\n    1\n}\n");
    let remote = mock_gateway(Script {
        exec_stdout: b"test result: ok. 3 passed; 0 failed; 0 ignored\n".to_vec(),
        exec_exit: Some(0),
        ..Script::default()
    })
    .await;
    let result = execute_tool(remote, &ws.root(), "code_test", serde_json::json!({}))
        .await
        .expect("test runs");
    assert!(!result.is_error);
    assert!(
        text_of(&result).contains("3 passed, 0 failed"),
        "{}",
        text_of(&result)
    );
}

#[tokio::test]
async fn code_test_accepts_test_filter_and_package_aliases() {
    let ws = rust_workspace("pub fn a() -> i32 {\n    1\n}\n");
    let remote = mock_gateway(Script {
        exec_stdout: b"test result: ok. 1 passed; 0 failed; 0 ignored\n".to_vec(),
        exec_exit: Some(0),
        ..Script::default()
    })
    .await;
    let res = execute_tool(
        remote,
        &ws.root(),
        "code_test",
        serde_json::json!({ "package": "t", "test_filter": "my_test" }),
    )
    .await
    .expect("test runs with package and test_filter aliases");
    assert!(!res.is_error);
    assert!(text_of(&res).contains("1 passed, 0 failed"));
}

#[tokio::test]
async fn code_test_passes_env_streams_each_result_and_reports_usage() {
    let ws = rust_workspace("pub fn a() -> i32 {\n    1\n}\n");
    let usage = prod_code_protocol::ExecUsage {
        cpu_user_ms: 1200,
        cpu_sys_ms: 300,
        max_rss_kb: 51200,
    };
    let script = Script {
        exec_stdout: b"running 2 tests\ntest a::adds ... ok\ntest a::fails ... FAILED\n\ntest result: FAILED. 1 passed; 1 failed; 0 ignored\n".to_vec(),
        exec_exit: Some(101),
        exec_usage: Some(usage),
        ..Script::default()
    };
    let seen = script.exec_env.clone();
    let remote = mock_gateway(script).await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_test",
        serde_json::json!({ "env": { "RUST_BACKTRACE": "1" } }),
    )
    .await
    .expect("test runs");
    assert!(result.is_error);
    assert!(
        seen.lock()
            .unwrap()
            .contains(&("RUST_BACKTRACE".to_string(), "1".to_string()))
    );
    let text = text_of(&result);
    assert!(text.contains("1 passed, 1 failed"), "{text}");
    assert!(text.contains(&usage.render()), "{text}");

    for bad in [
        serde_json::json!({ "env": { "RUST_BACKTRACE": 1 } }),
        serde_json::json!({ "env": ["RUST_BACKTRACE=1"] }),
        serde_json::json!({ "env": { "A": "1" }, "fix": true, "timeout_secs": 1 }),
    ] {
        let tool = if bad.get("fix").is_some() {
            "code_check"
        } else {
            "code_test"
        };
        let err = execute_tool(remote, &ws.root(), tool, bad.clone())
            .await
            .expect_err(&format!("{bad} is refused"));
        assert!(format!("{err}").contains("env"), "{err}");
    }

    // Each result is handed over as its line arrives, though the lines come in pieces.
    let mut events = Vec::new();
    let report = prod_code_mcp::verify::run_verify_with(
        remote,
        &ws.root(),
        None,
        prod_code_mcp::verify::VerifyKind::Test,
        None,
        0,
        &[],
        |event| events.push(event),
    )
    .await
    .expect("test runs");
    use prod_code_mcp::verify::RunEvent;
    assert_eq!(
        events,
        vec![
            RunEvent::Test {
                name: "a::adds".into(),
                ok: true
            },
            RunEvent::Test {
                name: "a::fails".into(),
                ok: false
            },
        ]
    );
    assert_eq!(report.usage, Some(usage));
}

#[tokio::test]
async fn code_diagnose_failure_reports_clean_and_failing_runs() {
    let ws = rust_workspace("pub fn a() -> i32 {\n    1\n}\n");
    let clean_remote = mock_gateway(Script {
        exec_stdout: b"test result: ok. 2 passed; 0 failed\n".to_vec(),
        exec_exit: Some(0),
        ..Script::default()
    })
    .await;
    let clean = execute_tool(
        clean_remote,
        &ws.root(),
        "code_diagnose_failure",
        serde_json::json!({}),
    )
    .await
    .expect("diagnose runs");
    assert!(!clean.is_error);
    assert!(text_of(&clean).contains("2 passed, 0 failed"));
    assert!(text_of(&clean).contains("no failures"));

    let failing_stdout = "running 1 test\ntest test_foo ... FAILED\n\nfailures:\n\n---- test_foo stdout ----\nassertion failed\n\nfailures:\n    test_foo\n\ntest result: FAILED. 0 passed; 1 failed\n";
    let failing_remote = mock_gateway(Script {
        exec_stdout: failing_stdout.as_bytes().to_vec(),
        exec_exit: Some(101),
        ..Script::default()
    })
    .await;
    let failing = execute_tool(
        failing_remote,
        &ws.root(),
        "code_diagnose_failure",
        serde_json::json!({}),
    )
    .await
    .expect("diagnose runs");
    assert!(failing.is_error);
    let text = text_of(&failing);
    assert!(text.contains("0 passed, 1 failed"), "{text}");
    assert!(text.contains("test_foo"), "{text}");
}

#[tokio::test]
async fn code_search_renders_hits() {
    let ws = rust_workspace("pub fn foo() {}\n");
    let remote = mock_gateway(Script {
        search_hits: vec![SearchHit {
            file: "src/lib.rs".to_string(),
            line: 1,
            kind: "function".to_string(),
            name: "foo".to_string(),
            container: None,
            signature: "pub fn foo()".to_string(),
            doc: "does the thing".to_string(),
            score: None,
            rank_reasons: None,
        }],
        ..Script::default()
    })
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_search",
        serde_json::json!({ "query": "does the thing" }),
    )
    .await
    .expect("the search runs");
    assert!(!result.is_error);
    assert!(text_of(&result).contains("foo"), "{}", text_of(&result));
}

#[tokio::test]
async fn code_shadow_run_ranks_and_can_apply_the_winner() {
    let ws = rust_workspace("pub fn a() -> i32 {\n    1\n}\n");
    let remote = mock_gateway(Script {
        shadow_results: vec![ShadowHypothesisResult {
            name: "h1".to_string(),
            exit_code: Some(0),
            duration_ms: 15,
            timed_out: false,
            error: None,
            output_tail: Some(b"test result: ok. 1 passed; 0 failed\n".to_vec()),
            output_len: 30,
        }],
        ..Script::default()
    })
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_shadow_run",
        serde_json::json!({
            "hypotheses": [ { "name": "h1", "edits": [ { "path": "src/lib.rs", "new_text": "pub fn a() -> i32 {\n    2\n}\n" } ] } ] ,
            "argv": ["cargo", "test"]
        }),
    )
    .await
    .expect("shadow run runs");
    assert!(!result.is_error);
    assert!(text_of(&result).contains("h1"), "{}", text_of(&result));

    let apply_remote = mock_gateway(Script {
        shadow_results: vec![ShadowHypothesisResult {
            name: "h1".to_string(),
            exit_code: Some(0),
            duration_ms: 15,
            timed_out: false,
            error: None,
            output_tail: Some(b"test result: ok. 1 passed; 0 failed\n".to_vec()),
            output_len: 30,
        }],
        ..Script::default()
    })
    .await;
    let applied = execute_tool(
        apply_remote,
        &ws.root(),
        "code_shadow_run",
        serde_json::json!({
            "hypotheses": [ { "name": "h1", "edits": [ { "path": "src/lib.rs", "new_text": "pub fn a() -> i32 {\n    2\n}\n" } ] } ],
            "argv": ["cargo", "test"],
            "apply": true
        }),
    )
    .await
    .expect("shadow run runs");
    assert!(!applied.is_error);
    assert_eq!(
        std::fs::read_to_string(ws.path("src/lib.rs")).unwrap(),
        "pub fn a() -> i32 {\n    2\n}\n"
    );
}

#[tokio::test]
async fn code_shadow_run_honors_tail_bytes_without_truncating_to_2000() {
    let ws = rust_workspace("pub fn a() -> i32 {\n    1\n}\n");
    let mut large_output = Vec::new();
    large_output.extend_from_slice(b"TAIL_PROBE_BEGIN\n");
    large_output.extend(vec![b'x'; 3500]);
    large_output.extend_from_slice(b"\nTAIL_PROBE_END\n");

    let remote = mock_gateway(Script {
        shadow_results: vec![ShadowHypothesisResult {
            name: "tail-check".to_string(),
            exit_code: Some(1),
            duration_ms: 15,
            timed_out: false,
            error: None,
            output_len: large_output.len() as u64,
            output_tail: Some(large_output.clone()),
        }],
        ..Script::default()
    })
    .await;

    let result = execute_tool(
        remote,
        &ws.root(),
        "code_shadow_run",
        serde_json::json!({
            "hypotheses": [ { "name": "tail-check", "edits": [ { "path": "src/lib.rs", "new_text": "pub fn a() -> i32 { 2 }" } ] } ],
            "argv": ["python3", "-c", "sys.exit(1)"],
            "tail_bytes": 6000
        }),
    )
    .await
    .expect("shadow run runs");
    assert!(result.is_error);
    let text = text_of(&result);
    assert!(
        text.contains("TAIL_PROBE_BEGIN"),
        "report must contain TAIL_PROBE_BEGIN when within tail_bytes: {text}"
    );
    assert!(
        text.contains("TAIL_PROBE_END"),
        "report must contain TAIL_PROBE_END: {text}"
    );
    assert!(text.contains("of 3533 bytes"), "{text}");
    assert!(!text.contains("last 2000 of"), "{text}");
}

#[tokio::test]
async fn code_shadow_run_supports_in_memory_ram_mode() {
    let ws = rust_workspace("pub fn a() -> i32 {\n    1\n}\n");
    let remote = mock_gateway(Script {
        shadow_results: vec![ShadowHypothesisResult {
            name: "h1".to_string(),
            exit_code: Some(0),
            duration_ms: 10,
            timed_out: false,
            error: None,
            output_tail: Some(b"test result: ok. 1 passed; 0 failed\n".to_vec()),
            output_len: 30,
        }],
        ..Script::default()
    })
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_shadow_run",
        serde_json::json!({
            "hypotheses": [ { "name": "h1", "edits": [ { "path": "src/lib.rs", "new_text": "pub fn a() -> i32 {\n    2\n}\n" } ] } ],
            "argv": ["cargo", "test"],
            "in_memory": true
        }),
    )
    .await
    .expect("shadow run runs");
    assert!(!result.is_error);
    let text = text_of(&result);
    assert!(text.contains("overlay-ram mode"), "{text}");
    assert!(text.contains("winner: h1"), "{text}");

    let ram_remote = mock_gateway(Script {
        shadow_results: vec![ShadowHypothesisResult {
            name: "h1".to_string(),
            exit_code: Some(0),
            duration_ms: 10,
            timed_out: false,
            error: None,
            output_tail: Some(b"test result: ok. 1 passed; 0 failed\n".to_vec()),
            output_len: 30,
        }],
        ..Script::default()
    })
    .await;
    let ram_result = execute_tool(
        ram_remote,
        &ws.root(),
        "code_shadow_run",
        serde_json::json!({
            "hypotheses": [ { "name": "h1", "edits": [ { "path": "src/lib.rs", "new_text": "pub fn a() -> i32 {\n    2\n}\n" } ] } ],
            "argv": ["cargo", "test"],
            "ram": true
        }),
    )
    .await
    .expect("shadow run runs with ram alias");
    assert!(!ram_result.is_error);
    let ram_text = text_of(&ram_result);
    assert!(ram_text.contains("overlay-ram mode"), "{ram_text}");
}

#[tokio::test]
async fn code_source_reads_a_file_from_the_gateway_host() {
    let ws = workspace();
    let remote = mock_gateway(Script {
        read_file: Some(b"line one\nline two\nline three\n".to_vec()),
        ..Script::default()
    })
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_source",
        serde_json::json!({ "path": "/usr/lib/rust/lib.rs", "line": 2, "context": 1 }),
    )
    .await
    .expect("read runs");
    let text = text_of(&result);
    assert!(text.contains("line two"), "{text}");

    let missing_remote = mock_gateway(Script {
        read_file: None,
        ..Script::default()
    })
    .await;
    let err = execute_tool(
        missing_remote,
        &ws.root(),
        "code_source",
        serde_json::json!({ "path": "/no/such/file" }),
    )
    .await
    .expect_err("a missing remote file is an error");
    assert!(format!("{err:#}").contains("no such file"), "{err:#}");
}

#[tokio::test]
async fn code_source_reads_local_workspace_file_directly() {
    let ws = workspace();
    write(&ws, "src/hello.rs", "fn hello() { println!(\"local\"); }\n");
    commit(&ws);
    let result = execute_tool(
        nowhere(),
        &ws.root(),
        "code_source",
        serde_json::json!({ "path": "src/hello.rs", "line": 1, "context": 1 }),
    )
    .await
    .expect("reads local source directly");
    let text = text_of(&result);
    assert!(text.contains("fn hello()"), "{text}");
}

#[tokio::test]
async fn code_source_explains_cross_repository_workspace_scope_on_external_read_failure() {
    let ws = workspace();
    let other = tempfile::tempdir().unwrap();
    let path = other.path().join("src/lib.rs");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "pub fn source() {}\n").unwrap();
    let remote = scripted_gateway(Arc::new(|_, _| serde_json::Value::Null)).await;
    let error = execute_tool(
        remote,
        &ws.root(),
        "code_source",
        serde_json::json!({ "path": path.to_string_lossy() }),
    )
    .await
    .expect_err("a failed cross-repository read should explain its supported scope");
    let text = format!("{error:#}");
    assert!(text.contains("another local checkout"), "{text}");
    assert!(
        text.contains("session rooted in the target repository"),
        "{text}"
    );
    assert!(
        text.contains("cross-repository reads are not supported"),
        "{text}"
    );
}

#[tokio::test]
async fn code_status_reports_health() {
    let ws = workspace();
    let remote = mock_gateway(Script::default()).await;
    let result = execute_tool(remote, &ws.root(), "code_status", serde_json::json!({}))
        .await
        .expect("status runs");
    let text = text_of(&result);
    assert!(text.contains("Status: HEALTHY"), "{text}");
    assert!(text.contains("Uptime: 2h 1m 5s"), "{text}");
}

#[tokio::test]
async fn code_sync_uses_worktree_identity_and_remote_workspace() {
    let temp = tempfile::tempdir().expect("temporary repository");
    let origin = temp.path().join("origin-repository");
    std::fs::create_dir_all(origin.join("src")).expect("source directory");
    assert!(
        std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&origin)
            .status()
            .expect("initialize origin")
            .success()
    );
    for (key, value) in [("user.name", "Test"), ("user.email", "test@example.com")] {
        assert!(
            std::process::Command::new("git")
                .args(["config", key, value])
                .current_dir(&origin)
                .status()
                .expect("configure origin")
                .success()
        );
    }
    std::fs::write(
        origin.join("Cargo.toml"),
        "[package]\nname = \"t\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .expect("write manifest");
    std::fs::write(origin.join("src/lib.rs"), "pub fn a() {}\n").expect("write source");
    for args in [&["add", "."][..], &["commit", "-qm", "initial"][..]] {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(&origin)
                .status()
                .expect("commit origin")
                .success()
        );
    }
    let worktree = temp.path().join("worktrees/task/attempt-0");
    std::fs::create_dir_all(worktree.parent().expect("worktree parent"))
        .expect("create worktree parent");
    assert!(
        std::process::Command::new("git")
            .args([
                "worktree",
                "add",
                "-q",
                "-b",
                "sync-task",
                worktree.to_str().expect("UTF-8 worktree path"),
            ])
            .current_dir(&origin)
            .status()
            .expect("create linked worktree")
            .success()
    );
    let identity = prod_code_mcp::sync::workspace_identity(&worktree);
    assert!(identity.name.starts_with("origin-repository--wt-"));
    let origin_name = prod_code_mcp::sync::workspace_identity(&origin).name;
    assert_eq!(identity.base.as_deref(), Some(origin_name.as_str()));

    let script = Script::default();
    let probes = script.sync_probe_requests.clone();
    let syncs = script.sync_requests.clone();
    let remote = mock_gateway(script).await;
    let result = execute_tool(remote, &worktree, "code_sync", serde_json::json!({}))
        .await
        .expect("sync runs");
    let probe_requests = probes.lock().unwrap();
    assert_eq!(probe_requests.len(), 1);
    assert_eq!(probe_requests[0].0.as_deref(), Some(identity.name.as_str()));
    assert_eq!(probe_requests[0].1.as_deref(), Some(origin_name.as_str()));
    assert!(probe_requests[0].2.contains(&"Cargo.toml".to_string()));
    assert!(probe_requests[0].2.contains(&"src/lib.rs".to_string()));
    drop(probe_requests);
    let sync_requests = syncs.lock().unwrap();
    assert_eq!(sync_requests.len(), 1);
    assert_eq!(sync_requests[0].0.as_deref(), Some(identity.name.as_str()));
    assert!(sync_requests[0].1.contains(&"src/lib.rs".to_string()));
    drop(sync_requests);
    let text = text_of(&result);
    assert!(text.contains("Fast-Sync Completed"), "{text}");
    assert!(text.contains("Files planned: 2"), "{text}");
    assert!(text.contains("Files updated: 2"), "{text}");
    assert!(
        text.contains(&format!("Remote workspace: /gateway/{}", identity.name)),
        "{text}"
    );
}

const TWICE: &str = "pub fn a(x: u32) -> u32 {\n    let y = x * 2;\n    y + 1\n}\n\npub fn b(x: u32) -> u32 {\n    let y = x * 2;\n    y\n}\n";
const TWICE_EXTRACTED: &str = "pub fn a(x: u32) -> u32 {\n    let y = fun_name(x);\n    y + 1\n}\n\nfn fun_name(x: u32) -> u32 {\n    let y = x * 2;\n    y\n}\n\npub fn b(x: u32) -> u32 {\n    let y = x * 2;\n    y\n}\n";

/// `code_extract_function` with `duplicates: false` extracts the selection alone, names the
/// function, and writes with `apply` without asking the compiler (no duplicate was replaced).
#[tokio::test]
async fn extract_function_alone_names_the_function_and_writes() {
    let ws = workspace();
    let lib = write(&ws, "src/lib.rs", TWICE);
    commit(&ws);
    let path = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "prodCode/applyAssist" => answers::whole_file(&path, TWICE, TWICE_EXTRACTED),
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;
    let args = |apply: bool| {
        serde_json::json!({ "path": "src/lib.rs", "line": 2, "character": 5,
            "end_line": 2, "end_character": 19, "name": "doubled",
            "duplicates": false, "apply": apply })
    };
    let dry = execute_tool(remote, &ws.root(), "code_extract_function", args(false))
        .await
        .expect("the dry run reports");
    let text = text_of(&dry);
    assert!(text.contains("`fn doubled` extracted"), "{text}");
    assert!(
        text.contains("the selection now reads `let y = doubled(x);`"),
        "{text}"
    );
    assert!(
        !text.contains("compiler"),
        "no duplicate, no compiler: {text}"
    );
    assert_eq!(ws.read("src/lib.rs"), TWICE);

    let written = execute_tool(remote, &ws.root(), "code_extract_function", args(true))
        .await
        .expect("it writes");
    assert!(
        text_of(&written).contains("[applied]"),
        "{}",
        text_of(&written)
    );
    let now = ws.read("src/lib.rs");
    assert!(now.contains("fn doubled(x: u32) -> u32 {"), "{now}");
    assert!(
        now.contains("pub fn b(x: u32) -> u32 {\n    let y = x * 2;"),
        "{now}"
    );
}

/// `code_move_module` reports a module move, then writes it with `apply`: the file moves, the
/// declaration goes to the new parent, and the old file is gone.
#[tokio::test]
async fn move_module_reports_then_moves_the_file() {
    let ws = workspace();
    write(
        &ws,
        "Cargo.toml",
        "[package]\nname = \"mm\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(&ws, "src/lib.rs", "pub mod a;\npub mod c;\n");
    write(&ws, "src/a.rs", "pub mod b;\n");
    write(&ws, "src/a/b.rs", "pub fn f() {}\n");
    write(&ws, "src/c.rs", "pub fn g() {}\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "textDocument/references" => serde_json::json!([]),
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;
    let args = |apply: bool| serde_json::json!({ "path": "src/a/b.rs", "to": "src/c/b.rs", "apply": apply });
    let dry = execute_tool(remote, &ws.root(), "code_move_module", args(false))
        .await
        .expect("the dry run reports");
    let text = text_of(&dry);
    assert!(text.contains("src/a/b.rs -> src/c/b.rs"), "{text}");
    assert!(text.contains("nothing was written"), "{text}");
    assert!(ws.root().join("src/a/b.rs").exists());

    let written = execute_tool(remote, &ws.root(), "code_move_module", args(true))
        .await
        .expect("it writes");
    assert!(
        text_of(&written).contains("[applied]"),
        "{}",
        text_of(&written)
    );
    assert!(!ws.root().join("src/a/b.rs").exists());
    assert_eq!(ws.read("src/c/b.rs"), "pub fn f() {}\n");
    assert_eq!(ws.read("src/c.rs"), "pub mod b;\n\npub fn g() {}\n");
    assert_eq!(ws.read("src/a.rs"), "");
}

#[tokio::test]
async fn python_move_keeps_module_header_before_inserted_import() {
    let source = "#!/usr/bin/env python3\n# coding: utf-8\n\"\"\"Example module.\"\"\"\nfrom __future__ import annotations\ndef helper():\n    return 1\nvalue = helper()\n";
    let ws = Workspace::new(&[("src/example.py", source), ("src/extracted.py", "")]);
    let remote = scripted_gateway(Arc::new(|_, _| serde_json::Value::Null)).await;
    execute_tool(
        remote,
        &ws.root(),
        "code_move",
        serde_json::json!({
            "path": "src/example.py",
            "line": 5,
            "character": 5,
            "to": "src/extracted.py",
            "apply": true,
            "force": true
        }),
    )
    .await
    .expect("move should succeed");
    let result = std::fs::read_to_string(ws.path("src/example.py")).unwrap();
    assert!(result.starts_with("#!/usr/bin/env python3\n# coding: utf-8\n\"\"\"Example module.\"\"\"\nfrom __future__ import annotations\nfrom src.extracted import helper\n"), "{result}");
    assert!(result.contains("value = helper()"), "{result}");
    let parsed = std::process::Command::new("python3")
        .args([
            "-c",
            "import ast, sys; ast.parse(open(sys.argv[1], encoding='utf-8').read())",
        ])
        .arg(ws.path("src/example.py"))
        .output()
        .expect("python3 should be available for the Python move test");
    assert!(
        parsed.status.success(),
        "{}",
        String::from_utf8_lossy(&parsed.stderr)
    );
}

#[tokio::test]
async fn python_move_refuses_uncarried_module_level_dependencies() {
    let ws = Workspace::new(&[
        (
            "src/example.py",
            "LIMIT = 10\ndef helper(x):\n    return x + 1\ndef entry(x):\n    return helper(x) + LIMIT\n",
        ),
        ("src/extracted.py", ""),
    ]);
    let remote = scripted_gateway(Arc::new(|_, _| serde_json::Value::Null)).await;
    let error = execute_tool(
        remote,
        &ws.root(),
        "code_move",
        serde_json::json!({
            "path": "src/example.py",
            "line": 5,
            "character": 5,
            "to": "src/extracted.py",
            "apply": false
        }),
    )
    .await
    .expect_err("the unsupported dependency boundary should refuse an invalid move");
    let text = format!("{error:#}");
    assert!(
        text.contains("module-level declarations not carried"),
        "{text}"
    );
    assert!(text.contains("LIMIT"), "{text}");
    assert!(text.contains("helper"), "{text}");
    assert_eq!(
        std::fs::read_to_string(ws.path("src/example.py")).unwrap(),
        "LIMIT = 10\ndef helper(x):\n    return x + 1\ndef entry(x):\n    return helper(x) + LIMIT\n"
    );
}

#[tokio::test]
async fn moving_a_private_rust_function_to_a_sibling_module_widens_its_visibility() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"private_move_visibility\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        ),
        ("src/lib.rs", "mod parent;\nmod sibling;\n"),
        (
            "src/parent.rs",
            "fn caller() { helper(); }\nfn helper() {}\n",
        ),
        ("src/sibling.rs", ""),
    ]);
    let source = ws.path("src/parent.rs");
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "textDocument/documentSymbol" => {
            let uri = params
                .pointer("/textDocument/uri")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default();
            if uri.ends_with("parent.rs") {
                serde_json::json!([
                    answers::document_symbol("caller", 12, 1, 1, 26),
                    answers::document_symbol("helper", 12, 2, 2, 15)
                ])
            } else {
                serde_json::Value::Null
            }
        }
        "textDocument/references" => answers::locations(&source, &[(1, 15)]),
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_move",
        serde_json::json!({
            "path": "src/parent.rs",
            "line": 2,
            "character": 4,
            "to": "src/sibling.rs",
            "apply": false
        }),
    )
    .await
    .expect("the move preview should be returned");
    let text = text_of(&result);
    assert!(text.contains("pub(crate) fn helper()"), "{text}");
    assert!(text.contains("use crate::sibling::helper;"), "{text}");
    assert!(!text.contains("E0432"), "{text}");
    assert!(!text.contains("E0425"), "{text}");
}

const TRAIT_ONE: &str = "pub trait T {\n    fn f(&self, a: u8, b: u8) -> u8;\n}\n\npub struct S;\n\nimpl T for S {\n    fn f(&self, a: u8, _b: u8) -> u8 {\n        a\n    }\n}\n\npub fn g(s: &S) -> u8 {\n    s.f(1, 2)\n}\n";

/// `code_safe_delete` on a trait method's parameter removes it from the trait, the
/// implementation and the call, by position (#194).
#[tokio::test]
async fn safe_delete_removes_a_trait_method_parameter_everywhere() {
    let ws = workspace();
    let lib = write(&ws, "src/lib.rs", TRAIT_ONE);
    commit(&ws);
    let l = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "textDocument/implementation" => answers::locations(&l, &[(8, 8)]),
        "textDocument/references" => answers::locations(&l, &[(8, 8), (14, 7)]),
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_safe_delete",
        serde_json::json!({ "path": "src/lib.rs", "line": 2, "character": 24 }),
    )
    .await
    .expect("it runs");
    let text = text_of(&result);
    assert!(
        text.contains("leaves `T::f`: 2 declaration(s), 1 call(s)"),
        "{text}"
    );
    assert!(text.contains("[applied]"), "{text}");
    let now = ws.read("src/lib.rs");
    assert!(now.contains("fn f(&self, a: u8) -> u8;"), "{now}");
    assert!(now.contains("fn f(&self, a: u8) -> u8 {"), "{now}");
    assert!(now.contains("s.f(1)"), "{now}");
}

const MOVE_M: &str = "pub struct A {\n    pub n: u32,\n}\n\npub struct B {\n    pub m: u32,\n}\n\nimpl A {\n    pub fn sum(&self, b: &B) -> u32 {\n        self.n + b.m + { let b = 1; b }\n    }\n}\n\npub fn f(a: &A, b: &B) -> u32 {\n    a.sum(b)\n}\n";

/// `code_move_method` reports the move, and with no inherent `impl` for the new type makes one
/// right after the type's declaration.
#[tokio::test]
async fn move_method_makes_an_impl_when_the_type_has_none() {
    let ws = workspace();
    write(
        &ws,
        "Cargo.toml",
        "[package]\nname = \"mm\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    let lib = write(&ws, "src/lib.rs", MOVE_M);
    commit(&ws);
    let l = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "textDocument/definition" => answers::locations(&l, &[(5, 12)]),
        // The parameter `b` (10:23) is used once; the inner `let b` is another binding (#207).
        "textDocument/references"
            if params
                .pointer("/position/character")
                .and_then(|c| c.as_u64())
                == Some(22) =>
        {
            answers::locations(&l, &[(11, 18)])
        }
        "textDocument/references" => answers::locations(&l, &[(16, 7)]),
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_move_method",
        serde_json::json!({ "path": "src/lib.rs", "line": 10, "character": 12, "to_param": "b", "apply": true }),
    )
    .await
    .expect("it runs");
    let text = text_of(&result);
    assert!(text.contains("`A::sum` is now `B::sum`"), "{text}");
    let now = ws.read("src/lib.rs");
    assert!(
        now.contains("pub struct B {\n    pub m: u32,\n}\n\nimpl B {\n    pub fn sum(&self, a: &A) -> u32 {\n        a.n + self.m + { let b = 1; b }\n    }\n}\n"),
        "{now}"
    );
    assert!(now.contains("    b.sum(&a)\n"), "{now}");
}

/// The public `code_move` operation can move an inherent method into a sibling module's impl of
/// the same type without changing callers.
#[tokio::test]
async fn inherent_method_moves_between_modules_of_same_type() {
    let ws = workspace();
    write(
        &ws,
        "prod-code.toml",
        "[rust]\nproc_macro_srv = \"disabled\"\n",
    );
    write(
        &ws,
        "Cargo.toml",
        "[package]\nname = \"same_type_move\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    let lib_text = r#"pub mod model;
pub mod operations;
pub mod sibling;
pub mod relative_import;
pub mod conflict;
pub mod conflicting_import;
pub mod other;
pub mod unverified;
pub fn call_existing() -> u32 { model::Widget::moved_existing(5) }
pub fn call_new() -> u32 { model::Widget::moved_new(7).count }
pub fn call_relative() -> u32 { model::Widget::moved_relative().count }
pub fn call_created() -> u32 { model::Widget::moved_created(9) }
pub fn call_back() -> u32 { model::LocalWidget::moved_back() }
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn methods_remain_available() {
        let value = model::Widget { count: 5 };
        assert_eq!(call_existing(), 6);
        assert_eq!(call_new(), 8);
        assert_eq!(call_relative(), 19);
        assert_eq!(call_created(), 12);
        assert_eq!(call_back(), 11);
        assert_eq!(value.existing(), 5);
    }
}
"#;
    let lib = write(&ws, "src/lib.rs", lib_text);
    let model = write(
        &ws,
        "src/model.rs",
        "pub struct Widget { pub count: u32 }\npub struct Marker(pub u32);\npub struct LocalWidget;\n\nimpl Widget {\n    pub fn existing(&self) -> u32 { self.count }\n}\n",
    );
    let operations = write(
        &ws,
        "src/operations.rs",
        "use crate::model::{LocalWidget, Widget};\npub fn existing_count(widget: &Widget) -> u32 { widget.count }\npub fn local_count(_: &LocalWidget) -> usize { 0 }\n\n/// Methods implemented outside the type's defining module.\n#[allow(dead_code)]\nimpl Widget {\n    pub fn moved_existing(value: u32) -> u32 { value + 1 }\n    pub fn moved_new(value: u32) -> Widget { Widget { count: value + 1 } }\n    pub fn moved_relative() -> Widget { Widget { count: 19 } }\n    pub fn moved_created(value: u32) -> u32 { value + 3 }\n    pub fn moved_conflicted() -> Widget { Widget { count: 17 } }\n}\n\nimpl LocalWidget {\n    pub fn moved_back() -> u32 { 11 }\n}\n",
    );
    write(
        &ws,
        "src/sibling.rs",
        "use super::model::{Marker, Widget as OtherWidget};\npub fn unrelated(value: &OtherWidget, marker: Marker) -> u32 { value.count + marker.0 }\n",
    );
    write(
        &ws,
        "src/relative_import.rs",
        "use super::model::Widget;\npub fn unrelated(value: Widget) -> u32 { value.count }\n",
    );
    let conflict_source = "pub struct Widget;\n";
    write(&ws, "src/conflict.rs", conflict_source);
    let other = write(&ws, "src/other.rs", "pub struct Widget;\n");
    let unverified_source = "use crate::other::Widget;\nimpl Widget { pub fn unrelated() {} }\n";
    write(&ws, "src/unverified.rs", unverified_source);
    let conflicting_import_source =
        "use crate::other::Widget;\npub fn keep(value: Widget) -> Widget { value }\n";
    write(&ws, "src/conflicting_import.rs", conflicting_import_source);
    commit(&ws);

    let artifact_dir = tempfile::tempdir().unwrap();
    let run_fixture = |name: &str| {
        let binary = artifact_dir.path().join(name);
        let compile = std::process::Command::new("rustc")
            .args(["--edition=2021", "--test"])
            .arg(ws.path("src/lib.rs"))
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(
            compile.status.success(),
            "fixture {name} must compile: {}",
            String::from_utf8_lossy(&compile.stderr)
        );
        let run = std::process::Command::new(binary).output().unwrap();
        assert!(
            run.status.success(),
            "fixture {name} must run: {}",
            String::from_utf8_lossy(&run.stderr)
        );
    };
    run_fixture("before");
    let line_of = |name: &str| {
        ws.read("src/operations.rs")
            .lines()
            .position(|line| line.contains(&format!("fn {name}")))
            .expect("the selected associated function is in the source") as u64
            + 1
    };

    let source_for_lsp = model.clone();
    let other_for_lsp = other.clone();
    let caller_for_lsp = lib.clone();
    let source_path_for_symbols = operations.clone();
    let lsp_answer = Arc::new(
        move |method: &str, params: &serde_json::Value| match method {
            "textDocument/documentSymbol" => {
                let uri = params
                    .pointer("/textDocument/uri")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                if uri.ends_with("operations.rs") {
                    let source = std::fs::read_to_string(&source_path_for_symbols).unwrap();
                    let symbols = source
                        .lines()
                        .enumerate()
                        .filter_map(|(index, line)| {
                            [
                                "moved_existing",
                                "moved_new",
                                "moved_relative",
                                "moved_created",
                                "moved_back",
                                "moved_conflicted",
                            ]
                            .iter()
                            .find(|name| line.contains(&format!("fn {name}")))
                            .map(|name| {
                                answers::document_symbol(
                                    name,
                                    6,
                                    index as u32 + 1,
                                    index as u32 + 1,
                                    12,
                                )
                            })
                        })
                        .collect();
                    serde_json::Value::Array(symbols)
                } else if uri.ends_with("conflict.rs") {
                    serde_json::json!([answers::document_symbol("Widget", 23, 1, 1, 12)])
                } else {
                    serde_json::json!([answers::document_symbol("unrelated", 12, 1, 1, 12)])
                }
            }
            "textDocument/definition" => {
                let uri = params
                    .pointer("/textDocument/uri")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                if uri.ends_with("unverified.rs") {
                    answers::locations(&other_for_lsp, &[(1, 12)])
                } else {
                    answers::locations(&source_for_lsp, &[(1, 12)])
                }
            }
            "textDocument/references" => answers::locations(&caller_for_lsp, &[]),
            "textDocument/diagnostic" => answers::no_diagnostics(),
            _ => serde_json::Value::Null,
        },
    );
    let remote = match std::env::var("PROD_CODE_ISSUE1702_GATEWAY") {
        Ok(address) => address.parse().expect("the live gateway address is valid"),
        Err(_) => scripted_gateway(lsp_answer).await,
    };

    let source_before_refusals = ws.read("src/operations.rs");
    let imported_conflict = execute_tool(
        remote,
        &ws.root(),
        "code_move",
        serde_json::json!({ "path": "src/operations.rs", "line": line_of("moved_conflicted"), "character": 12, "to": "src/conflicting_import.rs", "apply": true }),
    )
    .await;
    let imported_conflict_error = imported_conflict
        .map(|result| text_of(&result))
        .unwrap_or_else(|error| format!("{error:#}"));
    assert!(
        imported_conflict_error.contains("target already binds `Widget`"),
        "{imported_conflict_error}"
    );
    assert_eq!(ws.read("src/operations.rs"), source_before_refusals);
    assert_eq!(
        ws.read("src/conflicting_import.rs"),
        conflicting_import_source
    );
    let conflict = execute_tool(
        remote,
        &ws.root(),
        "code_move",
        serde_json::json!({ "path": "src/operations.rs", "line": line_of("moved_existing"), "character": 12, "to": "src/conflict.rs", "apply": true, "force": true }),
    )
    .await;
    let conflict_error = conflict
        .map(|result| text_of(&result))
        .unwrap_or_else(|error| format!("{error:#}"));
    assert!(
        conflict_error.contains("target declares a type named `Widget`"),
        "{conflict_error}"
    );
    let unverified = execute_tool(
        remote,
        &ws.root(),
        "code_move",
        serde_json::json!({ "path": "src/operations.rs", "line": line_of("moved_existing"), "character": 12, "to": "src/unverified.rs", "apply": true, "force": true }),
    )
    .await;
    let unverified_error = unverified
        .map(|result| text_of(&result))
        .unwrap_or_else(|error| format!("{error:#}"));
    assert!(
        unverified_error.contains("target contains an inherent impl for `Widget`"),
        "{unverified_error}"
    );
    assert_eq!(ws.read("src/operations.rs"), source_before_refusals);
    assert_eq!(ws.read("src/conflict.rs"), conflict_source);
    assert_eq!(ws.read("src/unverified.rs"), unverified_source);

    let result = execute_tool(
        remote,
        &ws.root(),
        "code_move",
        serde_json::json!({ "path": "src/operations.rs", "line": line_of("moved_existing"), "character": 12, "to": "src/sibling.rs", "apply": true }),
    )
    .await
    .expect("public code_move runs");
    let text = text_of(&result);
    let now = ws.read("src/operations.rs");
    assert!(!now.contains("fn moved_existing"), "{now}; {text}");
    let now_sibling = ws.read("src/sibling.rs");
    assert!(
        now_sibling.contains("impl crate::model::Widget"),
        "{now_sibling}; {text}"
    );
    assert!(
        now_sibling.contains("pub fn moved_existing(value: u32) -> u32"),
        "{now_sibling}"
    );
    assert!(
        now_sibling.contains("use super::model::{Marker, Widget as OtherWidget};"),
        "{now_sibling}"
    );
    assert_eq!(ws.read("src/lib.rs"), lib_text);
    run_fixture("after-existing-target");

    let result = execute_tool(
        remote,
        &ws.root(),
        "code_move",
        serde_json::json!({ "path": "src/operations.rs", "line": line_of("moved_new"), "character": 12, "to": "src/sibling.rs", "apply": true }),
    )
    .await
    .unwrap_or_else(|error| {
        panic!(
            "public code_move reuses a verified target impl: {error:#}; source was:\n{}",
            ws.read("src/operations.rs")
        )
    });
    let text = text_of(&result);
    let now = ws.read("src/operations.rs");
    assert!(!now.contains("fn moved_new"), "{now}; {text}");
    let now_sibling = ws.read("src/sibling.rs");
    assert!(
        now_sibling.contains("pub fn moved_new(value: u32) -> Widget"),
        "{now_sibling}"
    );
    assert!(
        now_sibling.contains("use crate::model::Widget;"),
        "{now_sibling}"
    );
    run_fixture("after-verified-target");

    let result = execute_tool(
        remote,
        &ws.root(),
        "code_move",
        serde_json::json!({ "path": "src/operations.rs", "line": line_of("moved_relative"), "character": 12, "to": "src/relative_import.rs", "apply": true }),
    )
    .await
    .expect("public code_move reuses the existing relative owner import");
    let text = text_of(&result);
    let relative_import = ws.read("src/relative_import.rs");
    assert!(!ws.read("src/operations.rs").contains("fn moved_relative"));
    assert!(
        relative_import.contains("impl crate::model::Widget"),
        "{relative_import}; {text}"
    );
    assert_eq!(
        relative_import.matches("use super::model::Widget;").count(),
        1,
        "{relative_import}"
    );
    run_fixture("after-relative-import");

    let result = execute_tool(
        remote,
        &ws.root(),
        "code_move",
        serde_json::json!({ "path": "src/operations.rs", "line": line_of("moved_back"), "character": 12, "to": "src/model.rs", "apply": true }),
    )
    .await
    .expect("public code_move returns an associated function to its owner module");
    let text = text_of(&result);
    let now = ws.read("src/operations.rs");
    assert!(!now.contains("fn moved_back"), "{now}; {text}");
    let now_model = ws.read("src/model.rs");
    assert!(
        now_model.contains("impl crate::model::LocalWidget"),
        "{now_model}"
    );
    assert!(
        now_model.contains("pub fn moved_back() -> u32"),
        "{now_model}"
    );
    assert!(
        !now_model.contains("use crate::model::LocalWidget;"),
        "{now_model}"
    );
    run_fixture("after-owner-target");

    let result = execute_tool(
        remote,
        &ws.root(),
        "code_move",
        serde_json::json!({ "path": "src/operations.rs", "line": line_of("moved_created"), "character": 12, "to": "src/new_sibling.rs", "apply": true }),
    )
    .await
    .expect("public code_move creates a sibling module");
    let text = text_of(&result);
    let now = ws.read("src/operations.rs");
    assert!(!now.contains("fn moved_created"), "{now}; {text}");
    let new_sibling = ws.read("src/new_sibling.rs");
    assert!(
        new_sibling.contains("impl crate::model::Widget"),
        "{new_sibling}; {text}"
    );
    assert!(
        new_sibling.contains("pub fn moved_created(value: u32) -> u32"),
        "{new_sibling}"
    );
    assert!(
        !new_sibling.contains("use crate::model::Widget;"),
        "{new_sibling}"
    );
    assert!(ws.read("src/lib.rs").contains("pub mod new_sibling;"));

    run_fixture("after-new-target");
}

/// `code_move_method` needs to know where to: a parameter for a method, a type for an
/// associated function, and exactly one of them.
#[tokio::test]
async fn move_method_asks_for_a_parameter_or_a_type() {
    let ws = workspace();
    write(&ws, "src/lib.rs", MOVE_M);
    commit(&ws);
    let remote = scripted_gateway(Arc::new(move |_, _| serde_json::Value::Null)).await;
    for args in [
        serde_json::json!({ "path": "src/lib.rs", "line": 10, "character": 12 }),
        serde_json::json!({ "path": "src/lib.rs", "line": 10, "character": 12, "to_param": "b", "to_type": "B" }),
    ] {
        let err = execute_tool(remote, &ws.root(), "code_move_method", args)
            .await
            .map(|r| text_of(&r))
            .unwrap_or_else(|e| format!("{e:#}"));
        assert!(
            err.contains("`to_param`") && err.contains("`to_type`"),
            "{err}"
        );
    }
}

/// `code_validate_edits` takes the change as a unified diff or as a WorkspaceEdit too: the diff
/// is applied in memory (a new file created, a deleted one named), and a hunk that fits nowhere
/// is refused by number (#200).
#[tokio::test]
async fn validate_edits_takes_a_diff_or_a_workspace_edit() {
    let ws = workspace();
    let lib = write(&ws, "src/lib.rs", "pub fn a() -> u8 {\n    1\n}\n");
    write(&ws, "src/old.rs", "pub fn o() {}\n");
    commit(&ws);
    let _ = lib;
    // The script plays the analyzer from the text it was sent: `"one"` where a `u8` is due is
    // the only error.
    let texts: Arc<std::sync::Mutex<std::collections::HashMap<String, String>>> = Arc::default();
    let t = Arc::clone(&texts);
    let remote = scripted_gateway(Arc::new(move |method, params| {
        let uri = params
            .pointer("/textDocument/uri")
            .and_then(|u| u.as_str())
            .unwrap_or("")
            .to_string();
        match method {
            "textDocument/didOpen" | "textDocument/didChange" => {
                let text = params
                    .pointer("/textDocument/text")
                    .or_else(|| params.pointer("/contentChanges/0/text"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                t.lock().unwrap().insert(uri, text.to_string());
                serde_json::Value::Null
            }
            "textDocument/diagnostic" => {
                let text = t.lock().unwrap().get(&uri).cloned().unwrap_or_default();
                if text.contains("\"one\"") {
                    answers::error_at(2, 5, "E0308", "mismatched types")
                } else {
                    answers::no_diagnostics()
                }
            }
            _ => serde_json::Value::Null,
        }
    }))
    .await;
    let diff = "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,3 +1,3 @@\n pub fn a() -> u8 {\n-    1\n+    \"one\"\n }\n--- /dev/null\n+++ b/src/new.rs\n@@ -0,0 +1 @@\n+pub fn n() {}\n--- a/src/old.rs\n+++ /dev/null\n@@ -1 +0,0 @@\n-pub fn o() {}\n";
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edits",
        serde_json::json!({ "diff": diff }),
    )
    .await
    .expect("it runs");
    let text = text_of(&result);
    assert!(
        text.contains("2 file(s) checked together: 1 error(s)"),
        "{text}"
    );
    // The deletion goes into the compiler's shadow; the analyzer says it cannot check it (#1322).
    assert!(
        text.contains(
            "analyzer: file deletions and their effects on remaining files are not checked"
        ),
        "{text}"
    );
    assert_eq!(ws.read("src/lib.rs"), "pub fn a() -> u8 {\n    1\n}\n");

    let stale = "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-pub fn b() {}\n+pub fn c() {}\n";
    let err = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edits",
        serde_json::json!({ "diff": stale }),
    )
    .await
    .map(|r| text_of(&r))
    .unwrap_or_else(|e| format!("{e:#}"));
    assert!(err.contains("hunk 1 of src/lib.rs does not apply"), "{err}");

    let uri = format!("file://{}", ws.root().join("src/lib.rs").display());
    let edit = serde_json::json!({ "changes": { uri: [ {
        "range": { "start": { "line": 1, "character": 4 }, "end": { "line": 1, "character": 5 } },
        "newText": "2"
    } ] } });
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_validate_edits",
        serde_json::json!({ "workspace_edit": edit }),
    )
    .await
    .expect("it runs");
    assert!(
        text_of(&result).contains("1 file(s) checked together"),
        "{}",
        text_of(&result)
    );
}

/// A caller the analyzer does not flag and whose name is not `test…` is still a test when an
/// attribute above it says so (`#[tokio::test]`), and `code_impact` lists it (#201).
#[tokio::test]
async fn code_impact_finds_a_test_by_its_attribute() {
    const WITH_CHECK: &str = "pub fn a() -> i32 {\n    1\n}\n\n#[cfg(test)]\nmod checks {\n    #[tokio::test]\n    async fn prices() {\n        super::a();\n    }\n}\n";
    let ws = rust_workspace(WITH_CHECK);
    let lib = write(
        &ws,
        "src/lib.rs",
        &WITH_CHECK.replacen("    1\n", "    10\n", 1),
    );
    let uri = format!("file://{}", std::fs::canonicalize(&lib).unwrap().display());
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "textDocument/documentSymbol" => {
            serde_json::json!([answers::document_symbol("a", 12, 1, 3, 8)])
        }
        "textDocument/prepareCallHierarchy" => serde_json::json!([{
            "name": "a", "kind": 12, "uri": uri,
            "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 2, "character": 1 } },
            "selectionRange": { "start": { "line": 0, "character": 7 }, "end": { "line": 0, "character": 8 } }
        }]),
        "callHierarchy/incomingCalls" => serde_json::json!([{
            "from": {
                "name": "prices", "kind": 12, "uri": uri,
                "range": { "start": { "line": 7, "character": 4 }, "end": { "line": 9, "character": 5 } },
                "selectionRange": { "start": { "line": 7, "character": 13 }, "end": { "line": 7, "character": 19 } }
            },
            "fromRanges": [{ "start": { "line": 8, "character": 15 }, "end": { "line": 8, "character": 16 } }]
        }]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_impact",
        serde_json::json!({ "depth": 2 }),
    )
    .await
    .expect("the analysis runs");
    let text = text_of(&result);
    assert!(text.contains("1 test(s)"), "{text}");
    assert!(text.contains("• prices  src/lib.rs:8"), "{text}");
    assert!(text.contains("cargo test --workspace -- prices"), "{text}");
}

/// A file written back from a node of another platform is named when its code changed, and
/// not when a formatter only laid it out again: rustfmt cannot depend on the platform (#234).
#[tokio::test]
async fn code_exec_names_a_platform_dependent_edit_but_not_a_reformat() {
    let original =
        "pub fn open() {\n    let mut win = 0u8; let _ = &mut win; // libc::openpty\n}\n";
    let other = if cfg!(target_os = "macos") {
        "linux x86_64"
    } else {
        "macos aarch64"
    };
    let run = |content: &'static str| async move {
        let ws = rust_workspace(original);
        let remote = mock_gateway(Script {
            exec_platform: Some(other.to_string()),
            exec_changes: vec![prod_code_protocol::FileDelta {
                relative_path: "src/lib.rs".to_string(),
                content: Some(content.as_bytes().to_vec()),
                is_executable: false,
            }],
            ..Script::default()
        })
        .await;
        text_of(
            &execute_tool(
                remote,
                &ws.root(),
                "code_exec",
                serde_json::json!({ "argv": ["cargo", "fmt"] }),
            )
            .await
            .expect("exec runs"),
        )
    };
    let formatted =
        run("pub fn open() {\n    let mut win = 0u8;\n    let _ = &mut win; // libc::openpty\n}\n")
            .await;
    assert!(formatted.contains(&format!("({other})")), "{formatted}");
    assert!(!formatted.contains("warning:"), "{formatted}");
    let edited =
        run("pub fn open() {\n    let win = 0u8; let _ = &win; // libc::openpty\n}\n").await;
    assert!(edited.contains("warning: the command ran on"), "{edited}");
    assert!(edited.contains("(src/lib.rs)"), "{edited}");
}

/// `code_lint` with `fix` on a Python project runs ruff's own fix mode on the node and brings
/// the file it rewrote back into the checkout, then lints again (#205).
#[tokio::test]
async fn lint_fix_runs_the_linters_own_fix_mode_for_python() {
    let ws = Workspace::new(&[
        (
            "pyproject.toml",
            "[project]\nname = \"shop\"\nversion = \"0.1.0\"\n",
        ),
        (
            "shop/pricing.py",
            "import os\ndef price(q: int) -> int:\n    return q\n",
        ),
    ]);
    let remote = mock_gateway(Script {
        exec_stdout: b"shop/pricing.py:1:8: F401 [*] `os` imported but unused\n".to_vec(),
        exec_exit: Some(1),
        exec_changes: vec![prod_code_protocol::FileDelta {
            relative_path: "shop/pricing.py".to_string(),
            content: Some(b"def price(q: int) -> int:\n    return q\n".to_vec()),
            is_executable: false,
        }],
        exec_changes_only_for: Some("--fix"),
        ..Script::default()
    })
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_lint",
        serde_json::json!({ "fix": true }),
    )
    .await;
    // ruff exits 1 here. That status fails the tool instead of hiding behind the file it
    // rewrote (#1349), and the rewritten file is still pulled into the checkout.
    let text = format!("{:#}", result.expect_err("the failed fix run is reported"));
    assert!(text.contains("F401"), "{text}");
    assert!(
        text.contains("fixes: `ruff check . --fix --output-format concise` failed with exit code 1; 1 changed file(s) already pulled: shop/pricing.py"),
        "{text}"
    );
    assert_eq!(
        ws.read("shop/pricing.py"),
        "def price(q: int) -> int:\n    return q\n"
    );
}

/// `code_definition {body: true}` returns the definition's code with the doc comment above
/// it, numbered, so an agent does not read the file or grep for it (#306): from the item's
/// outline range, and from its brackets where the server gives no outline.
#[tokio::test]
async fn a_definition_comes_with_its_code_when_asked() {
    let ws = workspace();
    let lib = write(
        &ws,
        "src/lib.rs",
        "/// Sums.\npub fn total(v: &[u8]) -> u8 {\n    v.iter().sum()\n}\n\npub fn caller() -> u8 {\n    total(&[1])\n}\n",
    );
    commit(&ws);
    for outline in [true, false] {
        let p = lib.clone();
        let remote = scripted_gateway(Arc::new(move |method, _| match method {
            "textDocument/definition" => answers::locations(&p, &[(2, 8)]),
            "textDocument/documentSymbol" if outline => serde_json::json!([{
                "name": "total",
                "kind": 12,
                "range": { "start": { "line": 1, "character": 0 }, "end": { "line": 3, "character": 1 } },
                "selectionRange": { "start": { "line": 1, "character": 7 }, "end": { "line": 1, "character": 12 } }
            }]),
            _ => serde_json::Value::Null,
        }))
        .await;
        let text = text_of(
            &execute_tool(
                remote,
                &ws.root(),
                "code_definition",
                serde_json::json!({ "path": "src/lib.rs", "line": 7, "character": 5, "body": true }),
            )
            .await
            .expect("definition"),
        );
        assert!(text.contains("src/lib.rs:2:8"), "{text}");
        assert!(
            text.contains("1 | /// Sums.")
                && text.contains("3 |     v.iter().sum()")
                && text.contains("4 | }"),
            "outline {outline}: {text}"
        );
        assert!(!text.contains("caller"), "outline {outline}: {text}");
    }
}

/// A name the checkout declares once resolves to it, though the standard library has the
/// same name: gopls lists both, and the checkout's comes first on a tie (#345).
#[tokio::test]
async fn the_checkouts_own_symbol_wins_a_tie_with_the_standard_librarys() {
    let ws = workspace();
    let config = write(
        &ws,
        "config.go",
        "package config\n\nfunc Load() int { return 1 }\n",
    );
    commit(&ws);
    let stdlib_dir = tempfile::tempdir().expect("stdlib");
    let atomic = stdlib_dir.path().join("atomic.go");
    std::fs::write(&atomic, "package atomic\n\nfunc Load() int { return 2 }\n").expect("atomic.go");
    let (c, a) = (config.clone(), atomic.clone());
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" => serde_json::Value::Array(vec![
            answers::symbol("Load", 12, &a, 3, 6),
            answers::symbol("Load", 12, &c, 3, 6),
        ]),
        "textDocument/hover" => hover_naming_its_file(params),
        _ => serde_json::Value::Null,
    }))
    .await;
    let text = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_hover",
            serde_json::json!({ "symbol": "Load" }),
        )
        .await
        .expect("the checkout's Load resolves"),
    );
    assert!(text.contains("config.go"), "{text}");
}

#[tokio::test]
async fn absent_qualified_methods_never_resolve_to_unrelated_types() {
    for count in [1usize, 2] {
        let ws = workspace();
        let a = write(&ws, "src/a.rs", "pub fn try_recv() {}\n");
        let b = write(&ws, "src/b.rs", "pub fn try_recv() {}\n");
        let absent = write(&ws, "src/missing.rs", "pub struct Missing;\n");
        commit(&ws);
        let remote = scripted_gateway(Arc::new(move |method, params| match method {
            "workspace/symbol" if params["query"].as_str() == Some("Missing") => {
                serde_json::json!([answers::symbol("Missing", 23, &absent, 1, 12)])
            }
            "workspace/symbol" => {
                let mut a = answers::symbol("try_recv", 6, &a, 1, 8);
                a["containerName"] = serde_json::json!("AsyncConsumer<T>");
                let mut b = answers::symbol("try_recv", 6, &b, 1, 8);
                b["containerName"] = serde_json::json!("RingConsumer<T>");
                let mut hits = vec![a];
                if count == 2 {
                    hits.push(b);
                }
                serde_json::Value::Array(hits)
            }
            "textDocument/documentSymbol" => serde_json::json!([]),
            _ => serde_json::Value::Null,
        }))
        .await;
        let outcome =
            prod_code_mcp::tools::resolve_symbol(remote, &ws.root(), "Missing::try_recv", None)
                .await;
        assert!(
            outcome.is_err(),
            "absent qualifier selected an unrelated declaration: {outcome:?}"
        );
        let error = format!("{:#}", outcome.unwrap_err());
        assert!(
            error.contains("no symbol named `Missing::try_recv`"),
            "{error}"
        );
        assert!(
            !error.contains("is ambiguous"),
            "an absent qualified symbol is not ambiguous: {error}"
        );
    }
}

/// A type qualifier accepts its own generic container, but neither a substring container nor a
/// path hint can make another type eligible. A hint still disambiguates equally eligible hits.
#[tokio::test]
async fn qualified_members_require_an_exact_container_before_hints_break_ties() {
    let ws = workspace();
    let first = write(&ws, "src/first.rs", "pub fn try_recv() {}\n");
    let second = write(&ws, "src/second.rs", "pub fn try_recv() {}\n");
    let ring = write(&ws, "src/ring.rs", "pub fn try_recv() {}\n");
    commit(&ws);
    let (first_hit, second_hit, ring_hit) = (first.clone(), second.clone(), ring.clone());
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" if params["query"].as_str() == Some("try_recv") => {
            let mut first = answers::symbol("try_recv", 6, &first_hit, 1, 8);
            first["containerName"] = serde_json::json!("impl<T> AsyncConsumer<T>");
            let mut second = answers::symbol("try_recv", 6, &second_hit, 1, 8);
            second["containerName"] = serde_json::json!("AsyncConsumer<T>");
            let mut ring = answers::symbol("try_recv", 6, &ring_hit, 1, 8);
            ring["containerName"] = serde_json::json!("RingConsumer<T>");
            serde_json::json!([first, second, ring])
        }
        "workspace/symbol" | "textDocument/documentSymbol" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;

    let hit = prod_code_mcp::tools::resolve_symbol(
        remote,
        &ws.root(),
        "AsyncConsumer::try_recv",
        Some(&second),
    )
    .await
    .expect("a hint disambiguates members of the same generic type");
    assert_eq!(hit.path, second);

    let hit = prod_code_mcp::tools::resolve_symbol(
        remote,
        &ws.root(),
        "RingConsumer::try_recv",
        Some(&first),
    )
    .await
    .expect("a contradictory hint cannot override the type qualifier");
    assert_eq!(hit.path, ring);

    let error = prod_code_mcp::tools::resolve_symbol(
        remote,
        &ws.root(),
        "Consumer::try_recv",
        Some(&first),
    )
    .await
    .expect_err("a substring container is not the requested type");
    assert!(
        format!("{error:#}").contains("no symbol named `Consumer::try_recv`"),
        "{error:#}"
    );
}

/// Dotted containers from servers that spell owners as package/class paths carry the whole
/// owner. A matching terminal type does not erase a contradictory package segment.
#[tokio::test]
async fn dotted_member_containers_require_the_full_owner_path() {
    let ws = workspace();
    let alpha = write(&ws, "src/alpha.rs", "pub fn run() {}\n");
    let beta = write(&ws, "src/beta.rs", "pub fn run() {}\n");
    commit(&ws);
    let (alpha_hit, beta_hit) = (alpha.clone(), beta.clone());
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "workspace/symbol" => {
            let mut alpha = answers::symbol("alpha.Widget.run", 6, &alpha_hit, 1, 8);
            alpha["containerName"] = serde_json::json!("alpha.Widget");
            let mut beta = answers::symbol("beta.Widget.run", 6, &beta_hit, 1, 8);
            beta["containerName"] = serde_json::json!("beta.Widget");
            serde_json::json!([alpha, beta])
        }
        "textDocument/documentSymbol" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;

    let hit =
        prod_code_mcp::tools::resolve_symbol(remote, &ws.root(), "beta.Widget.run", Some(&alpha))
            .await
            .expect("the complete dotted owner resolves despite a contrary hint");
    assert_eq!(hit.path, beta);
    let error = prod_code_mcp::tools::resolve_symbol(remote, &ws.root(), "gamma.Widget.run", None)
        .await
        .expect_err("an absent dotted owner stays unresolved");
    assert!(
        format!("{error:#}").contains("no symbol named `gamma.Widget.run`"),
        "{error:#}"
    );
}

/// The outline fallback applies the same complete-owner rule as indexed members, including
/// when same-named types live below two modules in one file and the member has no index entry.
#[tokio::test]
async fn no_index_members_require_the_full_owner_path_in_the_outline() {
    let ws = workspace();
    let lib = write(
        &ws,
        "src/lib.rs",
        "pub mod alpha { pub struct Widget; impl Widget { pub fn run(&self) {} } }\n\
         pub mod beta { pub struct Widget; impl Widget { pub fn run(&self) {} } }\n",
    );
    commit(&ws);
    let indexed = lib.clone();
    let mut alpha_method = answers::document_symbol("run", 6, 1, 1, 57);
    alpha_method["containerName"] = serde_json::json!("alpha > impl Widget");
    let mut beta_method = answers::document_symbol("run", 6, 2, 2, 56);
    beta_method["containerName"] = serde_json::json!("beta > impl Widget");
    let outline = serde_json::json!([alpha_method, beta_method]);
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" if params["query"] == "Widget" => {
            let mut alpha = answers::symbol("Widget", 23, &indexed, 1, 28);
            alpha["containerName"] = serde_json::json!("alpha");
            let mut beta = answers::symbol("Widget", 23, &indexed, 2, 27);
            beta["containerName"] = serde_json::json!("beta");
            serde_json::json!([alpha, beta])
        }
        "workspace/symbol" if params["query"] == "run" => {
            serde_json::json!([answers::symbol("runner", 12, &indexed, 1, 1)])
        }
        "workspace/symbol" => serde_json::json!([]),
        "textDocument/documentSymbol" => outline.clone(),
        _ => serde_json::Value::Null,
    }))
    .await;

    for (symbol, line) in [("alpha::Widget::run", 1), ("beta::Widget::run", 2)] {
        let hit = prod_code_mcp::tools::resolve_symbol(remote, &ws.root(), symbol, None)
            .await
            .unwrap_or_else(|error| panic!("{symbol}: {error:#}"));
        assert_eq!(hit.line, line, "{symbol}");
    }
    for symbol in ["gamma::Widget::run", "alpha::Widget::missing"] {
        let result = prod_code_mcp::tools::resolve_symbol(remote, &ws.root(), symbol, None).await;
        assert!(result.is_err(), "{symbol} must stay unresolved: {result:?}");
    }
}

/// A real rust-analyzer indexes generic methods by their owning type. The absent member must
/// stay unresolved even when two other generic types have that member, while the real member
/// of the third type still resolves. Run against an isolated gateway built from this checkout.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires PROD_CODE_LIVE_GATEWAY pointing to an isolated source-built gateway"]
async fn a_real_rust_analyzer_keeps_absent_qualified_generic_methods_unresolved() {
    let remote = std::env::var("PROD_CODE_LIVE_GATEWAY")
        .expect("set PROD_CODE_LIVE_GATEWAY to run this integration test")
        .parse::<SocketAddr>()
        .expect("PROD_CODE_LIVE_GATEWAY must be a socket address");
    let dir = tempfile::Builder::new()
        .prefix("qualified-method-live-")
        .tempdir()
        .expect("checkout dir");
    let root = std::fs::canonicalize(dir.path()).expect("canonical root");
    for (rel, text) in [
        (
            "Cargo.toml",
            "[package]\nname = \"qualified-method-live\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "pub struct AsyncConsumer<T>(pub T);\n\
             impl<T> AsyncConsumer<T> { pub fn try_recv(&self) {} }\n\
             pub struct RingConsumer<T>(pub T);\n\
             impl<T> RingConsumer<T> { pub fn try_recv(&self) {} }\n\
             pub struct Missing;\n\
             impl Missing { pub fn recv(&self) {} }\n\
             pub mod alpha { pub struct Widget; impl Widget { pub fn run(&self) {} } }\n\
             pub mod beta { pub struct Widget; impl Widget { pub fn run(&self) {} } }\n",
        ),
    ] {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().expect("parent dir")).expect("mkdir");
        std::fs::write(path, text).expect("write fixture");
    }
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&root)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("git runs")
    };
    assert!(git(&["init", "-q"]).success());
    assert!(git(&["add", "-A"]).success());
    assert!(
        git(&[
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "user.name=test",
            "commit",
            "-qm",
            "fixture",
        ])
        .success()
    );

    let mut absent = None;
    let mut present = None;
    for _ in 0..120 {
        absent = Some(
            prod_code_mcp::tools::resolve_symbol(remote, &root, "Missing::try_recv", None).await,
        );
        present =
            Some(prod_code_mcp::tools::resolve_symbol(remote, &root, "Missing::recv", None).await);
        if absent.as_ref().is_some_and(Result::is_err)
            && present.as_ref().is_some_and(Result::is_ok)
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    let absent = absent
        .expect("the resolver was queried")
        .expect_err("missing method stays unresolved");
    assert!(
        format!("{absent:#}").contains("no symbol named `Missing::try_recv`"),
        "{absent:#}"
    );
    let present = present
        .expect("the resolver was queried")
        .expect("the existing method resolves");
    assert_eq!(present.name, "recv");

    let alpha = prod_code_mcp::tools::resolve_symbol(remote, &root, "alpha::Widget::run", None)
        .await
        .expect("alpha's Widget method resolves");
    let beta = prod_code_mcp::tools::resolve_symbol(remote, &root, "beta::Widget::run", None)
        .await
        .expect("beta's Widget method resolves");
    assert_ne!(alpha.line, beta.line, "each module resolves its own method");
    for symbol in ["gamma::Widget::run", "alpha::Widget::missing"] {
        let result = prod_code_mcp::tools::resolve_symbol(remote, &root, symbol, None).await;
        assert!(result.is_err(), "{symbol} must stay unresolved: {result:?}");
    }
}

#[tokio::test]
async fn primary_review_qualified_member_requires_the_full_owner_path() {
    let ws = workspace();
    let file = write(
        &ws,
        "src/alpha.rs",
        "pub struct Widget; impl Widget { pub fn run() {} }\n",
    );
    commit(&ws);
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" if params["query"] == "run" => {
            let mut hit = answers::symbol("run", 6, &file, 1, 41);
            hit["containerName"] = serde_json::json!("Widget");
            serde_json::json!([hit])
        }
        "workspace/symbol" | "textDocument/documentSymbol" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;
    prod_code_mcp::tools::resolve_symbol(remote, &ws.root(), "alpha::Widget::run", None)
        .await
        .expect("the real full owner resolves");
    let result =
        prod_code_mcp::tools::resolve_symbol(remote, &ws.root(), "beta::Widget::run", None).await;
    assert!(
        result.is_err(),
        "a different module must not satisfy an explicit owner path: {result:?}"
    );
}

#[tokio::test]
async fn primary_review_module_path_does_not_override_a_different_member_owner() {
    let ws = workspace();
    let file = write(
        &ws,
        "src/alpha.rs",
        "pub struct Widget; impl Widget { pub fn run() {} }\n",
    );
    commit(&ws);
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" if params["query"] == "run" => {
            let mut hit = answers::symbol("run", 12, &file, 1, 41);
            hit["containerName"] = serde_json::json!("Widget");
            serde_json::json!([hit])
        }
        "workspace/symbol" | "textDocument/documentSymbol" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = prod_code_mcp::tools::resolve_symbol(remote, &ws.root(), "alpha::run", None).await;
    assert!(
        result.is_err(),
        "a type member is not a free function of the containing module: {result:?}"
    );
}

#[tokio::test]
async fn invalid_rename_coordinates_are_refused_before_any_analyzer_request_or_write() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for (line, character) in [
        (0_u64, 8_u64),
        (1, 0),
        (u32::MAX as u64 + 2, 8),
        (1, u32::MAX as u64 + 9),
    ] {
        for option in ["force", "comments", "accessors"] {
            let ws = workspace();
            let before = "pub fn old_name() {}\n";
            let lib = write(&ws, "src/lib.rs", before);
            commit(&ws);
            let requests = Arc::new(AtomicUsize::new(0));
            let observed = requests.clone();
            let path = lib.clone();
            let remote = scripted_gateway(Arc::new(move |method, _| {
                observed.fetch_add(1, Ordering::SeqCst);
                match method {
                    "textDocument/rename" => {
                        answers::whole_file(&path, before, "pub fn new_name() {}\n")
                    }
                    "textDocument/diagnostic" => answers::no_diagnostics(),
                    _ => serde_json::Value::Null,
                }
            }))
            .await;
            let mut args = serde_json::json!({"path": "src/lib.rs", "line": line, "character": character, "new_name": "new_name"});
            args[option] = serde_json::json!(true);
            let result = execute_tool(remote, &ws.root(), "code_rename", args).await;
            assert_eq!(
                std::fs::read_to_string(&lib).unwrap(),
                before,
                "{line}:{character} {option}: {result:?}"
            );
            let error = result.expect_err("invalid coordinate must be rejected before dispatch");
            assert!(
                error.to_string().contains("one-based coordinate"),
                "{error:#}"
            );
            assert_eq!(
                requests.load(Ordering::SeqCst),
                0,
                "invalid input reached the analyzer"
            );
        }
    }
}

#[tokio::test]
async fn advertised_position_tools_reject_invalid_numbers_before_dispatch() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let ws = rust_workspace("pub fn old_name() {}\n");
    let before = std::fs::read_to_string(ws.root().join("src/lib.rs")).unwrap();
    let requests = Arc::new(AtomicUsize::new(0));
    let observed = requests.clone();
    let remote = scripted_gateway(Arc::new(move |_, _| {
        observed.fetch_add(1, Ordering::SeqCst);
        serde_json::Value::Null
    }))
    .await;
    for tool in prod_code_mcp::tools::list_tools() {
        for field in ["line", "character", "end_line", "end_character"] {
            if tool.input_schema["properties"].get(field).is_none() {
                continue;
            }
            assert_eq!(tool.input_schema["properties"][field]["minimum"], 1);
            assert_eq!(tool.input_schema["properties"][field]["maximum"], u32::MAX);
            for invalid in [
                serde_json::json!(0),
                serde_json::json!(u32::MAX as u64 + 2),
                serde_json::json!(-1),
                serde_json::json!(1.5),
                serde_json::json!("1"),
                serde_json::Value::Null,
            ] {
                let mut args = serde_json::json!({"path":"src/lib.rs", "line":1, "character":8, "end_line":1, "end_character":9, "new_name":"changed", "id":"extract_variable", "force":true, "apply":true});
                args[field] = invalid;
                let error = execute_tool(remote, &ws.root(), &tool.name, args)
                    .await
                    .expect_err("invalid position must precede all other dispatch");
                assert!(
                    error.to_string().contains("one-based coordinate"),
                    "{} {field}: {error:#}",
                    tool.name
                );
            }
        }
    }
    assert_eq!(requests.load(Ordering::SeqCst), 0);
    assert_eq!(
        std::fs::read_to_string(ws.root().join("src/lib.rs")).unwrap(),
        before
    );
}

#[tokio::test]
async fn an_assist_refuses_partial_and_backwards_selections_without_writing() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let before = "pub fn a() { 1 + 1; }\n";
    let ws = rust_workspace(before);
    let path = ws.root().join("src/lib.rs");
    let requests = Arc::new(AtomicUsize::new(0));
    let observed = requests.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| {
        observed.fetch_add(1, Ordering::SeqCst);
        match method {
            "prodCode/applyAssist" => {
                answers::whole_file(&path, before, "pub fn a() { let x = 1 + 1; }\n")
            }
            _ => serde_json::Value::Null,
        }
    }))
    .await;
    for extra in [
        serde_json::json!({"end_line":1}),
        serde_json::json!({"end_character":14}),
        serde_json::json!({"end_line":1,"end_character":13}),
    ] {
        let mut args = serde_json::json!({"path":"src/lib.rs","line":1,"character":14,"id":"extract_variable"});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let result = execute_tool(remote, &ws.root(), "code_assist", args).await;
        assert!(result.is_err(), "invalid selection: {result:?}");
        assert_eq!(
            std::fs::read_to_string(ws.root().join("src/lib.rs")).unwrap(),
            before
        );
    }
    assert_eq!(requests.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn primary_review_zero_assist_line_must_not_apply_to_first_line() {
    let ws = workspace();
    let before = "pub fn a() { 1 + 1; }\n";
    let lib = write(&ws, "src/lib.rs", before);
    commit(&ws);
    let path = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "prodCode/applyAssist" => {
            answers::whole_file(&path, before, "pub fn a() { let x = 1 + 1; }\n")
        }
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_assist",
        serde_json::json!({"path":"src/lib.rs","line":0,"character":14,"id":"extract_variable"}),
    )
    .await;
    assert_eq!(
        std::fs::read_to_string(&lib).unwrap(),
        before,
        "invalid one-based line applied an action to a different position: {result:?}"
    );
}

#[tokio::test]
async fn primary_review_function_kind_still_has_a_type_owner() {
    let ws = workspace();
    let file = write(
        &ws,
        "src/alpha.rs",
        "pub struct Widget; impl Widget { pub fn run() {} }\n",
    );
    commit(&ws);
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" if params["query"] == "run" => {
            let mut hit = answers::symbol("run", 12, &file, 1, 41);
            hit["containerName"] = serde_json::json!("Widget");
            serde_json::json!([hit])
        }
        "workspace/symbol" | "textDocument/documentSymbol" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result = prod_code_mcp::tools::resolve_symbol(remote, &ws.root(), "alpha::run", None).await;
    assert!(
        result.is_err(),
        "a type member is not a free function of the containing module: {result:?}"
    );
}

#[tokio::test]
async fn primary_review_crate_root_qualifier_does_not_select_a_nested_function() {
    let ws = workspace();
    write(
        &ws,
        "Cargo.toml",
        "[package]\nname = \"actual-crate\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(&ws, "src/lib.rs", "pub mod child;\n");
    let file = write(&ws, "src/child.rs", "pub fn run() {}\n");
    commit(&ws);
    let hit_file = file.clone();
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" if params["query"] == "run" => {
            serde_json::json!([answers::symbol("run", 12, &hit_file, 1, 8)])
        }
        "workspace/symbol" | "textDocument/documentSymbol" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;
    for symbol in ["crate::run", "actual_crate::run"] {
        let hit = prod_code_mcp::tools::resolve_symbol(remote, &ws.root(), symbol, None).await;
        assert!(
            hit.is_err(),
            "root qualifier must not match a nested declaration: {symbol}: {hit:?}"
        );
    }
    let hit = prod_code_mcp::tools::resolve_symbol(remote, &ws.root(), "crate::child::run", None)
        .await
        .unwrap();
    assert_eq!(hit.path, file);
}

#[tokio::test]
async fn primary_review_crate_name_is_read_as_toml_including_comments() {
    let ws = workspace();
    write(
        &ws,
        "Cargo.toml",
        "[package] # package metadata\nname = \"actual-crate\" # crate name\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(&ws, "src/lib.rs", "pub mod child;\n");
    let file = write(&ws, "src/child.rs", "pub fn run() {}\n");
    commit(&ws);
    let hit_file = file.clone();
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" if params["query"] == "run" => {
            serde_json::json!([answers::symbol("run", 12, &hit_file, 1, 8)])
        }
        "workspace/symbol" | "textDocument/documentSymbol" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let hit =
        prod_code_mcp::tools::resolve_symbol(remote, &ws.root(), "actual_crate::child::run", None)
            .await
            .expect("valid TOML comments cannot hide the real crate name");
    assert_eq!(hit.path, file);
}

#[tokio::test]
async fn primary_review_qualified_stale_hit_must_name_the_current_source() {
    let ws = workspace();
    let file = write(
        &ws,
        "src/lib.rs",
        "pub struct Missing; impl Missing { pub fn recv() {} }\n",
    );
    commit(&ws);
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" if params["query"] == "try_recv" => {
            let mut hit = answers::symbol("try_recv", 12, &file, 1, 42);
            hit["containerName"] = serde_json::json!("Missing");
            serde_json::json!([hit])
        }
        "workspace/symbol" | "textDocument/documentSymbol" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let result =
        prod_code_mcp::tools::resolve_symbol(remote, &ws.root(), "Missing::try_recv", None).await;
    assert!(
        result.is_err(),
        "a stale index entry must not name an absent method: {result:?}"
    );
}

#[tokio::test]
async fn primary_review_qualified_outline_must_name_the_current_source() {
    let ws = workspace();
    let source = "pub struct Missing; impl Missing { pub fn recv() {} }\n";
    let file = write(&ws, "src/lib.rs", source);
    let col = source.find("recv").unwrap() as u32 + 1;
    commit(&ws);
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" if params["query"] == "Missing" => {
            serde_json::json!([answers::symbol("Missing", 23, &file, 1, 12)])
        }
        "workspace/symbol" => serde_json::json!([]),
        "textDocument/documentSymbol" => {
            let mut owner = answers::document_symbol("Missing", 23, 1, 1, 12);
            owner["children"] = serde_json::json!([
                answers::document_symbol("try_recv", 6, 1, 1, col),
                answers::document_symbol("recv", 6, 1, 1, col)
            ]);
            serde_json::json!([owner])
        }
        _ => serde_json::Value::Null,
    }))
    .await;
    let stale =
        prod_code_mcp::tools::resolve_symbol(remote, &ws.root(), "Missing::try_recv", None).await;
    assert!(
        stale.is_err(),
        "an outline is also required to match current source: {stale:?}"
    );
    let current = prod_code_mcp::tools::resolve_symbol(remote, &ws.root(), "Missing::recv", None)
        .await
        .unwrap();
    assert_eq!((current.name.as_str(), current.col), ("recv", col));
}

#[tokio::test]
async fn code_definition_resolves_trait_impl_in_hint_file_and_reads_body() {
    let ws = workspace();
    let api_source = "pub struct StrategyApi;\n";
    let api_file = write(&ws, "src/strategy/api.rs", api_source);
    let stream_source = "pub trait OrderManager {\n    fn order_please(&self);\n}\nimpl OrderManager for StrategyApi {\n    fn order_please(&self) {\n        println!(\"ordered\");\n    }\n}\n";
    let stream_file = write(&ws, "src/api2/hl/stream.rs", stream_source);
    commit(&ws);

    let stream_uri = format!("file://{}", stream_file.display());
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" if params["query"] == "StrategyApi" => {
            serde_json::json!([answers::symbol("StrategyApi", 23, &api_file, 1, 12)])
        }
        "workspace/symbol" => serde_json::json!([]),
        "textDocument/documentSymbol" if params["textDocument"]["uri"] == stream_uri => {
            let impl_sym =
                answers::document_symbol("impl OrderManager for StrategyApi", 23, 4, 8, 6);
            let method_sym = answers::document_symbol("order_please", 6, 5, 7, 8);
            serde_json::json!([answers::nested(impl_sym, vec![method_sym])])
        }
        "textDocument/documentSymbol" => serde_json::json!([]),
        "textDocument/definition" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;

    let res = execute_tool(
        remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({
            "path": "src/api2/hl/stream.rs",
            "symbol": "StrategyApi::order_please",
            "body": true
        }),
    )
    .await
    .expect("definition succeeds");

    let text = text_of(&res);
    assert!(text.contains("Definition:"), "{text}");
    assert!(text.contains("src/api2/hl/stream.rs:5:8"), "{text}");
    assert!(text.contains("fn order_please"), "{text}");
}

#[tokio::test]
async fn code_definition_defaults_to_body_true_and_respects_false() {
    let ws = workspace();
    let source = "pub fn compute_sum(a: i32, b: i32) -> i32 {\n    a + b\n}\n";
    let lib_file = write(&ws, "src/lib.rs", source);
    commit(&ws);

    let lib_uri = format!("file://{}", lib_file.display());
    let remote = scripted_gateway(Arc::new(move |method, _params| match method {
        "workspace/symbol" => {
            serde_json::json!([answers::symbol("compute_sum", 12, &lib_file, 1, 8)])
        }
        "textDocument/definition" => serde_json::json!([
            {
                "uri": lib_uri,
                "range": {
                    "start": { "line": 0, "character": 7 },
                    "end": { "line": 0, "character": 18 }
                }
            }
        ]),
        _ => serde_json::Value::Null,
    }))
    .await;

    // 1. Omit body parameter -> defaults to true and includes function body
    let def_default = execute_tool(
        remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({ "symbol": "compute_sum" }),
    )
    .await
    .expect("definition succeeds");
    let text_default = text_of(&def_default);
    assert!(text_default.contains("Definition:"), "{text_default}");
    assert!(text_default.contains("compute_sum"), "{text_default}");
    assert!(text_default.contains("a + b"), "{text_default}");

    // 2. Explicit body: false -> omits the code body
    let def_no_body = execute_tool(
        remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({ "symbol": "compute_sum", "body": false }),
    )
    .await
    .expect("definition succeeds with body: false");
    let text_no_body = text_of(&def_no_body);
    assert!(text_no_body.contains("Definition:"), "{text_no_body}");
    assert!(!text_no_body.contains("a + b"), "{text_no_body}");
}

#[tokio::test]
async fn code_definition_positional_on_outline_definition_falls_back_when_lsp_returns_empty() {
    let ws = workspace();
    let stream_source = "pub trait OrderManager {\n    fn order_please(&self);\n}\nimpl OrderManager for StrategyApi {\n    fn order_please(&self) {\n        println!(\"ordered\");\n    }\n}\n";
    let stream_file = write(&ws, "src/api2/hl/stream.rs", stream_source);
    commit(&ws);

    let stream_uri = format!("file://{}", stream_file.display());
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "textDocument/documentSymbol" if params["textDocument"]["uri"] == stream_uri => {
            let impl_sym =
                answers::document_symbol("impl OrderManager for StrategyApi", 23, 4, 8, 6);
            let method_sym = answers::document_symbol("order_please", 6, 5, 7, 8);
            serde_json::json!([answers::nested(impl_sym, vec![method_sym])])
        }
        "textDocument/definition" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;

    let res = execute_tool(
        remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({
            "path": "src/api2/hl/stream.rs",
            "line": 5,
            "character": 8,
            "body": true
        }),
    )
    .await
    .expect("positional definition succeeds");

    let text = text_of(&res);
    assert!(text.contains("Definition:"), "{text}");
    assert!(text.contains("src/api2/hl/stream.rs:5:8"), "{text}");
    assert!(text.contains("fn order_please"), "{text}");

    // Negative test: a position on `fn` (column 5) rather than the method name must return No definition found.
    let fn_token = execute_tool(
        remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({
            "path": "src/api2/hl/stream.rs",
            "line": 5,
            "character": 5,
            "body": true
        }),
    )
    .await
    .expect("positional definition runs");
    assert_eq!(text_of(&fn_token), "No definition found.");

    // Negative test: a position immediately after the identifier range (column 20, exclusive end) must return No definition found.
    let after_token = execute_tool(
        remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({
            "path": "src/api2/hl/stream.rs",
            "line": 5,
            "character": 20,
            "body": true
        }),
    )
    .await
    .expect("positional definition runs");
    assert_eq!(text_of(&after_token), "No definition found.");
}

#[tokio::test]
async fn swift_definition_uses_a_labelled_local_outline_when_lsp_returns_empty() {
    let ws = Workspace::new(&[
        ("Package.swift", "// swift-tools-version: 5.9\n"),
        (
            "Sources/App/TerminalController.swift",
            "struct TerminalController {\n    func newWindow() { print(\"ok\") }\n}\n",
        ),
    ]);
    let remote = scripted_gateway(Arc::new(|_, _| serde_json::Value::Null)).await;
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({
            "path": "Sources/App/TerminalController.swift",
            "line": 2,
            "character": 15
        }),
    )
    .await
    .expect("a local syntax-only Swift declaration should remain readable");
    let text = text_of(&result);
    assert!(text.contains("syntax-only local Swift outline"), "{text}");
    assert!(text.contains("func newWindow()"), "{text}");
    assert!(text.contains("print(\"ok\")"), "{text}");
}

#[tokio::test]
async fn code_references_finds_same_line_recursive_call_as_only_use() {
    let ws = workspace();
    let source = "pub fn recurse() { recurse(); }\n";
    let file = write(&ws, "src/lib.rs", source);
    commit(&ws);

    let uri = format!("file://{}", file.display());
    let def_path = file.clone();
    let caller_ret = file.clone();

    let remote = scripted_gateway(Arc::new(move |method, params| {
        let u = params["textDocument"]["uri"].as_str().unwrap_or_default();
        let pos = &params["position"];
        match method {
            "textDocument/references" if u == uri && pos["line"] == 0 && pos["character"] == 7 => {
                serde_json::json!([])
            }
            "textDocument/definition" if u == uri && pos["line"] == 0 && pos["character"] == 19 => {
                answers::locations(&def_path, &[(1, 8)])
            }
            "textDocument/references" if u == uri && pos["line"] == 0 && pos["character"] == 19 => {
                answers::locations(&caller_ret, &[(1, 20)])
            }
            _ => serde_json::Value::Null,
        }
    }))
    .await;

    let res = execute_tool(
        remote,
        &ws.root(),
        "code_references",
        serde_json::json!({
            "path": "src/lib.rs",
            "line": 1,
            "character": 8
        }),
    )
    .await
    .expect("references succeed via same-line recursive call");

    let text = text_of(&res);
    assert!(
        text.contains("asked from a use of `recurse` in the checkout"),
        "{text}"
    );
    assert!(text.contains("src/lib.rs:1:20"), "{text}");
    assert!(text.contains("Found 1 reference(s)"), "{text}");
}

#[tokio::test]
async fn code_references_skips_recursive_declaration_line_without_consuming_candidate_budget() {
    let ws = workspace();
    let source = "pub fn recurse() { recurse(); }\npub fn caller() { recurse(); }\n";
    let file = write(&ws, "src/lib.rs", source);
    commit(&ws);

    let uri = format!("file://{}", file.display());
    let def_path = file.clone();
    let caller_ret = file.clone();

    let remote = scripted_gateway(Arc::new(move |method, params| {
        let u = params["textDocument"]["uri"].as_str().unwrap_or_default();
        match method {
            "textDocument/references" if u == uri && params["position"]["line"] == 0 => {
                serde_json::json!([])
            }
            "textDocument/definition" if u == uri && params["position"]["line"] == 1 => {
                answers::locations(&def_path, &[(1, 8)])
            }
            "textDocument/references" if u == uri && params["position"]["line"] == 1 => {
                answers::locations(&caller_ret, &[(2, 19)])
            }
            _ => serde_json::Value::Null,
        }
    }))
    .await;

    let res = execute_tool(
        remote,
        &ws.root(),
        "code_references",
        serde_json::json!({
            "path": "src/lib.rs",
            "line": 1,
            "character": 8
        }),
    )
    .await
    .expect("references succeed via later use in same file");

    let text = text_of(&res);
    assert!(
        text.contains("asked from a use of `recurse` in the checkout"),
        "{text}"
    );
    assert!(text.contains("src/lib.rs:2:19"), "{text}");
    assert!(text.contains("Found 1 reference(s)"), "{text}");
}

#[tokio::test]
async fn code_references_falls_back_to_internal_checkout_use_when_declaration_returns_empty() {
    let ws = workspace();
    let shared_source = "pub struct OkxMoonshotMoveEnum;\nimpl OkxMoonshotMoveEnum {\n    pub fn new_from_name() {}\n}\n";
    let shared_file = write(&ws, "src/strategy2/okx_moonshotmove_enum.rs", shared_source);
    let caller_source = "use crate::strategy2::okx_moonshotmove_enum::OkxMoonshotMoveEnum;\nfn run() {\n    OkxMoonshotMoveEnum::new_from_name();\n}\n";
    let caller_file = write(&ws, "crates/hyperliquid-bot/src/main.rs", caller_source);
    commit(&ws);

    let shared_uri = format!("file://{}", shared_file.display());
    let caller_uri = format!("file://{}", caller_file.display());
    let shared_def = shared_file.clone();
    let caller_ret = caller_file.clone();

    let remote = scripted_gateway(Arc::new(move |method, params| {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
        match method {
            "textDocument/references" if uri == shared_uri => serde_json::json!([]),
            "textDocument/definition" if uri == caller_uri => {
                answers::locations(&shared_def, &[(3, 12)])
            }
            "textDocument/references" if uri == caller_uri => {
                answers::locations(&caller_ret, &[(3, 26)])
            }
            _ => serde_json::Value::Null,
        }
    }))
    .await;

    let res = execute_tool(
        remote,
        &ws.root(),
        "code_references",
        serde_json::json!({
            "path": "src/strategy2/okx_moonshotmove_enum.rs",
            "line": 3,
            "character": 12
        }),
    )
    .await
    .expect("references succeed via checkout use");

    let text = text_of(&res);
    assert!(
        text.contains("asked from a use of `new_from_name` in the checkout"),
        "{text}"
    );
    assert!(
        text.contains("crates/hyperliquid-bot/src/main.rs:3:26"),
        "{text}"
    );
    assert!(text.contains("Found 1 reference(s)"), "{text}");
}

#[tokio::test]
async fn code_references_discovers_references_across_multiple_targets_in_shared_source_tree() {
    let ws = workspace();
    let shared_source =
        "pub struct OrderStrategy;\nimpl OrderStrategy {\n    pub fn add_avg_deal(&self) {}\n}\n";
    let shared_file = write(&ws, "src/strategy2/order.rs", shared_source);
    let tester_source = "use crate::strategy2::order::OrderStrategy;\nfn test_orders() {\n    let s = OrderStrategy;\n    s.add_avg_deal();\n}\n";
    let tester_file = write(&ws, "crates/tester/src/lib.rs", tester_source);
    let binance_source = "use crate::strategy2::order::OrderStrategy;\nfn trade_binance() {\n    let s = OrderStrategy;\n    s.add_avg_deal();\n}\n";
    let binance_file = write(&ws, "crates/binance-bot/src/main.rs", binance_source);
    let kucoin_source = "use crate::strategy2::order::OrderStrategy;\nfn trade_kucoin() {\n    let s = OrderStrategy;\n    s.add_avg_deal();\n}\n";
    let kucoin_file = write(&ws, "crates/kucoin-bot/src/main.rs", kucoin_source);
    let unindexed_source = "fn unindexed() {\n    add_avg_deal();\n}\n";
    let unindexed_file = write(&ws, "crates/unindexed/src/main.rs", unindexed_source);
    commit(&ws);

    let shared_uri = format!("file://{}", shared_file.display());
    let binance_uri = format!("file://{}", binance_file.display());
    let kucoin_uri = format!("file://{}", kucoin_file.display());
    let unindexed_uri = format!("file://{}", unindexed_file.display());
    let shared_def = shared_file.clone();
    let tester_ret = tester_file.clone();
    let binance_ret = binance_file.clone();
    let kucoin_ret = kucoin_file.clone();

    let remote = scripted_gateway(Arc::new(move |method, params| {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
        match method {
            "textDocument/references" if uri == shared_uri => {
                answers::locations(&tester_ret, &[(4, 7)])
            }
            "textDocument/definition" if uri == binance_uri => {
                answers::locations(&shared_def, &[(3, 12)])
            }
            "textDocument/references" if uri == binance_uri => {
                answers::locations(&binance_ret, &[(4, 7)])
            }
            "textDocument/definition" if uri == kucoin_uri => {
                answers::locations(&shared_def, &[(3, 12)])
            }
            "textDocument/references" if uri == kucoin_uri => {
                answers::locations(&kucoin_ret, &[(4, 7)])
            }
            "textDocument/definition" if uri == unindexed_uri => serde_json::json!([]),
            _ => serde_json::Value::Null,
        }
    }))
    .await;

    let res = execute_tool(
        remote,
        &ws.root(),
        "code_references",
        serde_json::json!({
            "path": "src/strategy2/order.rs",
            "line": 3,
            "character": 12
        }),
    )
    .await
    .expect("multi-target references succeed");

    let text = text_of(&res);
    assert!(text.contains("Found 3 reference(s)"), "{text}");
    assert!(text.contains("crates/tester/src/lib.rs:4:7"), "{text}");
    assert!(
        text.contains("crates/binance-bot/src/main.rs:4:7"),
        "{text}"
    );
    assert!(text.contains("crates/kucoin-bot/src/main.rs:4:7"), "{text}");
    assert!(
        text.contains("(warning: references may have incomplete coverage across configured targets: unindexed call site(s) found in crates/unindexed/src/main.rs)"),
        "{text}"
    );
}

#[tokio::test]
async fn code_outline_returns_error_when_no_symbols_found() {
    let ws = workspace();
    write(&ws, "src/empty.rs", "// only comments\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "textDocument/documentSymbol" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let res = execute_tool(
        remote,
        &ws.root(),
        "code_outline",
        serde_json::json!({ "path": "src/empty.rs" }),
    )
    .await
    .expect("tool call executed");
    assert!(res.is_error, "expected error when no outline symbols found");
    assert!(text_of(&res).contains("no outline symbols found for src/empty.rs"));
}

#[tokio::test]
async fn code_slice_returns_error_when_no_items_found() {
    let ws = workspace();
    write(&ws, "src/empty.rs", "// comment\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|_, _| serde_json::Value::Null)).await;
    let res = execute_tool(
        remote,
        &ws.root(),
        "code_slice",
        serde_json::json!({ "path": "src/empty.rs", "line": 1, "character": 1 }),
    )
    .await;
    assert!(res.is_err() || res.unwrap().is_error);
}

#[tokio::test]
async fn code_references_finds_struct_field_by_bare_symbol_name() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"s\"\nversion = \"0.1.0\"\n",
        ),
        (
            "src/lib.rs",
            "pub struct Stats {\n    pub normalized_orders: u64,\n}\n\npub fn inspect(s: &Stats) -> u64 {\n    s.normalized_orders\n}\n",
        ),
    ]);
    let lib = ws.path("src/lib.rs");
    let remote = scripted_gateway(Arc::new(move |method, _params| {
        match method {
            // workspace/symbol returns empty for normalized_orders (simulating rust-analyzer omitting struct fields)
            "workspace/symbol" => serde_json::json!([]),
            "textDocument/documentSymbol" => serde_json::json!([
                {
                    "name": "Stats",
                    "kind": 23,
                    "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 2, "character": 1 } },
                    "selectionRange": { "start": { "line": 0, "character": 11 }, "end": { "line": 0, "character": 16 } },
                    "children": [
                        {
                            "name": "normalized_orders",
                            "kind": 8,
                            "range": { "start": { "line": 1, "character": 4 }, "end": { "line": 1, "character": 31 } },
                            "selectionRange": { "start": { "line": 1, "character": 8 }, "end": { "line": 1, "character": 25 } }
                        }
                    ]
                }
            ]),
            "textDocument/references" => {
                answers::locations(&lib, &[(6, 7)])
            }
            _ => serde_json::Value::Null,
        }
    }))
    .await;

    let result = execute_tool(
        remote,
        &ws.root(),
        "code_references",
        serde_json::json!({ "symbol": "normalized_orders" }),
    )
    .await
    .expect("resolves unindexed struct field and queries its references");

    assert!(text_of(&result).contains("Found 1 reference(s)"));
}

#[tokio::test]
async fn code_references_resolves_unexported_go_symbol_without_hint() {
    let ws = Workspace::new(&[
        ("go.mod", "module example.com/test\n\ngo 1.22\n"),
        (
            "internal/web/workspace_agent_state.go",
            "package web\n\nfunc restoreWorkspaceAgentStates() bool {\n    return true\n}\n\nfunc Run() {\n    restoreWorkspaceAgentStates()\n}\n",
        ),
    ]);
    let target = ws.path("internal/web/workspace_agent_state.go");
    let remote = scripted_gateway(Arc::new(move |method, _params| {
        match method {
            // gopls workspace/symbol returns empty for unexported symbols
            "workspace/symbol" => serde_json::json!([]),
            "textDocument/references" => answers::locations(&target, &[(7, 4)]),
            _ => serde_json::Value::Null,
        }
    }))
    .await;

    let start = std::time::Instant::now();
    let result = execute_tool(
        remote,
        &ws.root(),
        "code_references",
        serde_json::json!({ "symbol": "restoreWorkspaceAgentStates", "include_declarations": true }),
    )
    .await
    .expect("resolves unexported Go symbol without path hint");

    assert!(start.elapsed() < std::time::Duration::from_secs(3));
    assert!(text_of(&result).contains("Found 1 reference(s)"));
}

#[tokio::test]
async fn code_symbols_falls_back_to_nested_projects_on_fuzzy_search() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"root\"\nversion = \"0.1.0\"\n",
        ),
        ("src/lib.rs", "pub fn root_entry() {}\n"),
        ("scripts/cleaner.py", "def invalidate_cache():\n    pass\n"),
    ]);
    let cleaner_file = ws.path("scripts/cleaner.py");
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" if params["query"] == "cache invalidation" => {
            serde_json::json!([answers::symbol("invalidate_cache", 12, &cleaner_file, 1, 4)])
        }
        _ => serde_json::Value::Null,
    }))
    .await;

    let res = execute_tool(
        remote,
        &ws.root(),
        "code_symbols",
        serde_json::json!({ "query": "cache invalidation" }),
    )
    .await
    .expect("symbols succeeds via nested project fallback");

    let text = text_of(&res);
    assert!(text.contains("invalidate_cache"), "{text}");
    assert!(text.contains("scripts/cleaner.py:1:4"), "{text}");
}

#[tokio::test]
async fn code_definition_body_returns_symbol_body_without_dropping_connection() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"s\"\nversion = \"0.1.0\"\n",
        ),
        (
            "src/lib.rs",
            "pub struct Overlay {\n    pub active: bool,\n}\n\npub fn move_paths_in_text() {\n    let _ = 42;\n}\n",
        ),
    ]);
    let lib = ws.path("src/lib.rs");
    let lib_uri = format!("file://{}", lib.display());
    let lib_uri_clone = lib_uri.clone();
    let remote = scripted_gateway(Arc::new(move |method, _params| {
        match method {
            "workspace/symbol" => serde_json::json!([
                {
                    "name": "Overlay",
                    "kind": 23,
                    "location": {
                        "uri": lib_uri,
                        "range": { "start": { "line": 0, "character": 11 }, "end": { "line": 0, "character": 18 } }
                    }
                }
            ]),
            "textDocument/definition" => serde_json::json!([
                {
                    "uri": lib_uri_clone,
                    "range": { "start": { "line": 0, "character": 11 }, "end": { "line": 0, "character": 18 } }
                }
            ]),
            "textDocument/documentSymbol" => serde_json::json!([
                {
                    "name": "Overlay",
                    "kind": 23,
                    "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 2, "character": 1 } },
                    "selectionRange": { "start": { "line": 0, "character": 11 }, "end": { "line": 0, "character": 18 } },
                    "children": [
                        {
                            "name": "active",
                            "kind": 8,
                            "range": { "start": { "line": 1, "character": 4 }, "end": { "line": 1, "character": 21 } },
                            "selectionRange": { "start": { "line": 1, "character": 8 }, "end": { "line": 1, "character": 14 } }
                        }
                    ]
                }
            ]),
            _ => serde_json::Value::Null,
        }
    }))
    .await;

    let result = execute_tool(
        remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({ "symbol": "Overlay", "path": "src/lib.rs", "body": true }),
    )
    .await
    .expect("definition succeeds with body");

    let text = text_of(&result);
    assert!(text.contains("Definition:"), "{text}");
    assert!(text.contains("pub struct Overlay {"), "{text}");
    assert!(text.contains("pub active: bool,"), "{text}");
}

#[tokio::test]
async fn code_definition_reads_body_from_another_local_git_worktree() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"worktree_body\"\nversion = \"0.1.0\"\n",
        ),
        ("src/lib.rs", "pub struct Overlay { pub active: bool }\n"),
    ]);
    ws.commit();
    let sibling_parent = tempfile::tempdir().unwrap();
    let sibling_root = sibling_parent.path().join("sibling");
    let add = std::process::Command::new("git")
        .args(["worktree", "add", "--detach"])
        .arg(&sibling_root)
        .arg("HEAD")
        .current_dir(ws.root())
        .output()
        .unwrap();
    assert!(
        add.status.success(),
        "creating the sibling git worktree failed: {}",
        String::from_utf8_lossy(&add.stderr)
    );
    let sibling_source = sibling_root.join("src/lib.rs");
    std::fs::write(
        &sibling_source,
        "/// Body read from the sibling checkout.\npub struct Overlay {\n    pub sibling: u32,\n}\n",
    )
    .unwrap();
    let uri = url::Url::from_file_path(&sibling_source)
        .unwrap()
        .to_string();
    let uri_for_symbol = uri.clone();
    let sibling_source_for_definition = sibling_source.clone();
    let lsp: Answer = Arc::new(move |method, _| match method {
        "workspace/symbol" => serde_json::json!([{
            "name": "Overlay",
            "kind": 23,
            "location": {
                "uri": uri_for_symbol,
                "range": { "start": { "line": 1, "character": 11 }, "end": { "line": 1, "character": 18 } }
            }
        }]),
        "textDocument/definition" => answers::locations(&sibling_source_for_definition, &[(2, 12)]),
        "textDocument/documentSymbol" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    });
    let remote = mock_gateway(Script {
        lsp,
        read_file: None,
        ..Script::default()
    })
    .await;

    let result = execute_tool(
        remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({ "symbol": "Overlay", "path": "src/lib.rs", "body": true }),
    )
    .await
    .expect("definition lookup returns a body from the sibling worktree");
    let text = text_of(&result);
    assert!(
        text.contains("Body read from the sibling checkout"),
        "{text}"
    );
    assert!(text.contains("pub sibling: u32"), "{text}");
    assert!(!text.contains("pub active: bool"), "{text}");

    let remove = std::process::Command::new("git")
        .args(["worktree", "remove", "--force"])
        .arg(&sibling_root)
        .current_dir(ws.root())
        .output()
        .unwrap();
    assert!(
        remove.status.success(),
        "removing the sibling git worktree failed: {}",
        String::from_utf8_lossy(&remove.stderr)
    );
}

#[tokio::test]
async fn code_definition_empty_symbol_handled_gracefully() {
    let ws = workspace();
    write(&ws, "src/lib.rs", "pub fn existing() {}\n");
    commit(&ws);
    let remote = scripted_gateway(Arc::new(|method, _| match method {
        "workspace/symbol" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    }))
    .await;
    let res = execute_tool(
        remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({ "symbol": "NonExistentSymbol" }),
    )
    .await;
    // Should return an error result or Err, never panic
    assert!(res.is_err() || res.unwrap().is_error);
}

#[tokio::test]
async fn code_definition_concurrent_body_calls_succeed_without_transport_closed() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"s\"\nversion = \"0.1.0\"\n",
        ),
        (
            "src/lib.rs",
            "pub fn one() -> i32 { 1 }\npub fn two() -> i32 { 2 }\n",
        ),
    ]);
    let lib = ws.path("src/lib.rs");
    let lib_uri = format!("file://{}", lib.display());
    let u1 = lib_uri.clone();
    let u2 = lib_uri.clone();
    let remote = scripted_gateway(Arc::new(move |method, _params| {
        match method {
            "workspace/symbol" => serde_json::json!([
                {
                    "name": "one",
                    "kind": 12,
                    "location": {
                        "uri": u1,
                        "range": { "start": { "line": 0, "character": 7 }, "end": { "line": 0, "character": 10 } }
                    }
                },
                {
                    "name": "two",
                    "kind": 12,
                    "location": {
                        "uri": u2,
                        "range": { "start": { "line": 1, "character": 7 }, "end": { "line": 1, "character": 10 } }
                    }
                }
            ]),
            "textDocument/definition" => {
                let line = _params.pointer("/position/line").and_then(|v| v.as_u64()).unwrap_or(0);
                if line == 0 {
                    serde_json::json!([
                        {
                            "uri": lib_uri,
                            "range": { "start": { "line": 0, "character": 7 }, "end": { "line": 0, "character": 10 } }
                        }
                    ])
                } else {
                    serde_json::json!([
                        {
                            "uri": lib_uri,
                            "range": { "start": { "line": 1, "character": 7 }, "end": { "line": 1, "character": 10 } }
                        }
                    ])
                }
            }
            "textDocument/documentSymbol" => serde_json::json!([
                {
                    "name": "one",
                    "kind": 12,
                    "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 25 } },
                    "selectionRange": { "start": { "line": 0, "character": 7 }, "end": { "line": 0, "character": 10 } }
                },
                {
                    "name": "two",
                    "kind": 12,
                    "range": { "start": { "line": 1, "character": 0 }, "end": { "line": 1, "character": 25 } },
                    "selectionRange": { "start": { "line": 1, "character": 7 }, "end": { "line": 1, "character": 10 } }
                }
            ]),
            _ => serde_json::Value::Null,
        }
    }))
    .await;

    let root = ws.root();
    let fut1 = execute_tool(
        remote,
        &root,
        "code_definition",
        serde_json::json!({ "symbol": "one", "path": "src/lib.rs", "body": true }),
    );
    let fut2 = execute_tool(
        remote,
        &root,
        "code_definition",
        serde_json::json!({ "symbol": "two", "path": "src/lib.rs", "body": true }),
    );

    let (res1, res2) = tokio::join!(fut1, fut2);
    let r1 = res1.expect("first concurrent call succeeds");
    let r2 = res2.expect("second concurrent call succeeds");

    let t1 = text_of(&r1);
    let t2 = text_of(&r2);
    assert!(t1.contains("pub fn one"), "{t1}");
    assert!(t2.contains("pub fn two"), "{t2}");
}

#[tokio::test]
async fn qualified_symbol_fast_path_queries_type_outline_before_common_member_name() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let ws = workspace();
    let source = "pub struct Server;\nimpl Server {\n    pub fn new() -> Self { Server }\n}\n";
    let file = write(&ws, "src/lib.rs", source);
    commit(&ws);

    let searched_new = Arc::new(AtomicBool::new(false));
    let searched_new_seen = searched_new.clone();
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" => {
            let q = params["query"].as_str().unwrap_or("");
            if q == "new" {
                searched_new_seen.store(true, Ordering::SeqCst);
                serde_json::Value::Array(Vec::new())
            } else if q == "Server" {
                serde_json::json!([answers::symbol("Server", 23, &file, 1, 12)])
            } else {
                serde_json::json!([])
            }
        }
        "textDocument/documentSymbol" => {
            let ty = answers::document_symbol("Server", 23, 1, 1, 12);
            let mut imp = answers::document_symbol("impl Server", 19, 2, 4, 6);
            imp["children"] = serde_json::json!([answers::document_symbol("new", 6, 3, 3, 12)]);
            serde_json::json!([ty, imp])
        }
        _ => serde_json::Value::Null,
    }))
    .await;

    let hit = prod_code_mcp::tools::resolve_symbol(remote, &ws.root(), "Server::new", None)
        .await
        .expect("Server::new resolves via owning type outline");
    assert_eq!((hit.line, hit.col), (3, 12));
    assert!(
        !searched_new.load(Ordering::SeqCst),
        "fast path must not search workspace/symbol for common method name `new`"
    );
}

#[tokio::test]
async fn code_callers_returns_partial_tree_when_server_time_budget_expires() {
    let ws = workspace();
    let lib = write(
        &ws,
        "src/lib.rs",
        "pub fn leaf() {}\npub fn caller_a() { leaf(); }\npub fn caller_b() { leaf(); }\npub fn top() { caller_a(); }\n",
    );
    commit(&ws);
    let path = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "textDocument/prepareCallHierarchy" => serde_json::json!([
            { "name": "leaf", "uri": format!("file://{}", path.display()),
              "selectionRange": { "start": { "line": 0, "character": 7 }, "end": { "line": 0, "character": 11 } } }
        ]),
        "callHierarchy/incomingCalls" => {
            let name = params["item"]["name"].as_str().unwrap_or("");
            if name == "leaf" {
                serde_json::json!([
                    { "from": { "name": "caller_a", "uri": format!("file://{}", path.display()),
                                "selectionRange": { "start": { "line": 1, "character": 7 }, "end": { "line": 1, "character": 15 } } },
                      "fromRanges": [ { "start": { "line": 1, "character": 20 }, "end": { "line": 1, "character": 24 } } ] },
                    { "from": { "name": "caller_b", "uri": format!("file://{}", path.display()),
                                "selectionRange": { "start": { "line": 2, "character": 7 }, "end": { "line": 2, "character": 15 } } },
                      "fromRanges": [ { "start": { "line": 2, "character": 20 }, "end": { "line": 2, "character": 24 } } ] }
                ])
            } else {
                // Well past the budget below, which a loaded node still needs for the first level.
                std::thread::sleep(std::time::Duration::from_millis(1000));
                serde_json::json!([
                    { "from": { "name": "top", "uri": format!("file://{}", path.display()),
                                "selectionRange": { "start": { "line": 3, "character": 7 }, "end": { "line": 3, "character": 10 } } },
                      "fromRanges": [ { "start": { "line": 3, "character": 15 }, "end": { "line": 3, "character": 23 } } ] }
                ])
            }
        }
        _ => serde_json::Value::Null,
    }))
    .await;

    let res = execute_tool(
        remote,
        &ws.root(),
        "code_callers",
        serde_json::json!({
            "path": "src/lib.rs",
            "line": 1,
            "character": 8,
            "depth": 3,
            "budget_ms": 400
        }),
    )
    .await
    .expect("callers returns partial tree instead of timing out");
    let out = text_of(&res);
    assert!(out.contains("`leaf`: 2 caller(s)"), "{out}");
    assert!(out.contains("caller_a"), "{out}");
    assert!(out.contains("caller_b"), "{out}");
    assert!(
        out.contains("truncated at depth 1 after") && out.contains("rerun with depth=2"),
        "{out}"
    );
}

#[tokio::test]
async fn code_symbols_with_substring_or_prefix_hits_does_not_scan_nested_projects() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "pub fn handle_structural_search() {}\npub fn reserve_slot() {}\n",
        ),
        ("nested/go.mod", "module example.com/nested\n\ngo 1.22\n"),
        (
            "nested/main.go",
            "package main\n// structural_search and reserve_ mentioned here\nfunc main() {}\n",
        ),
    ]);
    let lib = ws.path("src/lib.rs");
    let searches = Arc::new(AtomicUsize::new(0));
    let searches_clone = Arc::clone(&searches);
    let remote = scripted_gateway(Arc::new(move |method, params| match method {
        "workspace/symbol" => {
            let count = searches_clone.fetch_add(1, Ordering::SeqCst) + 1;
            let q = params["query"].as_str().unwrap_or("");
            if count == 1 && q == "structural_search" {
                serde_json::json!([answers::symbol("handle_structural_search", 12, &lib, 1, 8)])
            } else {
                panic!("unexpected nested project workspace/symbol query #{count} for `{q}`");
            }
        }
        _ => serde_json::Value::Null,
    }))
    .await;

    let out = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_symbols",
            serde_json::json!({ "query": "structural_search" }),
        )
        .await
        .expect("code_symbols succeeds without querying nested project"),
    );
    assert!(out.contains("handle_structural_search"), "{out}");
    assert_eq!(searches.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn agent_friction_aliases_path_suggestions_and_loaded_unindexed_declarations() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "pub mod plan;\npub fn outer() {\n    fn inner_helper() {}\n}\n",
        ),
        ("src/plan/mod.rs", "pub fn run_plan() {}\n"),
    ]);
    let lib = ws.path("src/lib.rs");
    let lib_for_gw = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, params| {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
        match method {
            "workspace/symbol" => serde_json::json!([]),
            "textDocument/hover" if uri.ends_with("src/lib.rs") => {
                answers::hover("fn inner_helper()")
            }
            "textDocument/definition" if uri.ends_with("src/lib.rs") => {
                answers::locations(&lib_for_gw, &[(3, 8)])
            }
            _ => serde_json::Value::Null,
        }
    }))
    .await;

    // 1. Missing path suggests `src/plan/mod.rs` when `src/plan.rs` was split into a directory module.
    let err = execute_tool(
        remote,
        &ws.root(),
        "code_source",
        serde_json::json!({ "path": "src/plan.rs" }),
    )
    .await
    .expect_err("src/plan.rs does not exist");
    let msg = format!("{err:#}");
    assert!(
        msg.contains("did you mean `src/plan/mod.rs`?"),
        "expected nearest path suggestion in error, got: {msg}"
    );

    let outline_err = execute_tool(
        remote,
        &ws.root(),
        "code_outline",
        serde_json::json!({ "path": "src/plan.rs" }),
    )
    .await
    .expect_err("src/plan.rs outline fails");
    let outline_msg = format!("{outline_err:#}");
    assert!(
        outline_msg.contains("did you mean `src/plan/mod.rs`?"),
        "expected nearest path suggestion in outline error, got: {outline_msg}"
    );

    // 2. `code_source` accepts `file` as an alias for `path`.
    let src_text = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_source",
            serde_json::json!({ "file": "src/plan/mod.rs" }),
        )
        .await
        .expect("code_source with `file` alias succeeds"),
    );
    assert!(src_text.contains("pub fn run_plan()"), "{src_text}");

    // 3. `code_exec` missing argument message names both `argv` and `command`.
    let exec_err = execute_tool(remote, &ws.root(), "code_exec", serde_json::json!({}))
        .await
        .expect_err("empty code_exec fails");
    let exec_msg = format!("{exec_err:#}");
    assert!(
        exec_msg.contains("Missing 'argv' argument") && exec_msg.contains("command"),
        "{exec_msg}"
    );

    // 4. `code_definition` resolves a declaration in a loaded file (`!hover.is_null()`) even when
    // `workspace/symbol` omits it, instead of failing with `ask by its position`.
    let def_text = text_of(
        &execute_tool(
            remote,
            &ws.root(),
            "code_definition",
            serde_json::json!({ "symbol": "inner_helper" }),
        )
        .await
        .expect("code_definition resolves loaded unindexed declaration"),
    );
    assert!(def_text.contains("fn inner_helper()"), "{def_text}");
}

/// Issue #1122: `code_references` annotates every hit with `[in <enclosing_symbol>]` and renders
/// `±context` numbered lines around each hit when `context > 0`.
#[tokio::test]
async fn code_references_includes_enclosing_symbol_and_optional_context_lines() {
    let ws = workspace();
    let lib = write(
        &ws,
        "src/lib.rs",
        "pub fn target_fn() {}\n\npub fn caller_one() {\n    let x = 1;\n    target_fn();\n    let y = 2;\n}\n\nimpl Widget {\n    pub fn caller_two(&self) {\n        target_fn();\n    }\n}\n",
    );
    commit(&ws);
    let path = lib.clone();
    let remote = scripted_gateway(Arc::new(move |method, _| match method {
        "textDocument/references" => answers::locations(&path, &[(1, 8), (5, 5), (11, 9)]),
        _ => serde_json::Value::Null,
    }))
    .await;

    // 1. Default (`context: 0`) includes `[in <enclosing_symbol>]` on each reference line.
    let res_default = execute_tool(
        remote,
        &ws.root(),
        "code_references",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8 }),
    )
    .await
    .expect("default references run");
    let text_default = text_of(&res_default);
    assert!(
        text_default.contains(":1:8 [in target_fn]"),
        "expected `[in target_fn]` on line 1, got:\n{text_default}"
    );
    assert!(
        text_default.contains(":5:5 [in caller_one]"),
        "expected `[in caller_one]` on line 5, got:\n{text_default}"
    );
    assert!(
        text_default.contains(":11:9 [in Widget::caller_two]"),
        "expected `[in Widget::caller_two]` on line 11, got:\n{text_default}"
    );
    assert!(
        !text_default.contains("    > "),
        "context=0 should not emit context lines:\n{text_default}"
    );

    // 2. `context: 1` renders ±1 numbered lines around each hit with `>` on the matched line.
    let res_ctx = execute_tool(
        remote,
        &ws.root(),
        "code_references",
        serde_json::json!({ "path": "src/lib.rs", "line": 1, "character": 8, "context": 1 }),
    )
    .await
    .expect("references with context=1 run");
    let text_ctx = text_of(&res_ctx);
    assert!(text_ctx.contains(":5:5 [in caller_one]"), "{text_ctx}");
    assert!(text_ctx.contains("  4 |     let x = 1;"), "{text_ctx}");
    assert!(text_ctx.contains(">   5 |     target_fn();"), "{text_ctx}");
    assert!(text_ctx.contains("  6 |     let y = 2;"), "{text_ctx}");
}

/// Issue #1123: `code_definition`, `code_references`, `code_hover`, and `code_callers` accept
/// `symbols: [...]` to resolve and query multiple symbols in a single batch call sharing one
/// session/sync and reporting missing symbols inline without failing the batch.
#[tokio::test]
async fn batch_symbol_queries_group_results_and_report_inline_errors() {
    let ws = rust_workspace(
        "pub fn sym_one() -> i32 { 1 }\npub fn sym_two() -> i32 { 2 }\npub fn sym_three() -> i32 { 3 }\npub fn sym_four() -> i32 { 4 }\n",
    );
    let lib = ws.path("src/lib.rs");
    let p = lib.clone();
    let sync_probes: SyncProbeLog = Arc::default();

    let remote = mock_gateway(Script {
        sync_probe_requests: Arc::clone(&sync_probes),
        lsp: Arc::new(move |method, params| match method {
            "workspace/symbol" => {
                let q = params
                    .pointer("/query")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                match q {
                    "sym_one" => serde_json::json!([answers::symbol("sym_one", 12, &p, 1, 8)]),
                    "sym_two" => serde_json::json!([answers::symbol("sym_two", 12, &p, 2, 8)]),
                    "sym_three" => serde_json::json!([answers::symbol("sym_three", 12, &p, 3, 8)]),
                    "sym_four" => serde_json::json!([answers::symbol("sym_four", 12, &p, 4, 8)]),
                    _ => serde_json::json!([]),
                }
            }
            "textDocument/definition" => {
                let line = params
                    .pointer("/position/line")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as u32
                    + 1;
                answers::locations(&p, &[(line, 8)])
            }
            _ => serde_json::Value::Null,
        }),
        ..Default::default()
    })
    .await;

    let res = execute_tool(
        remote,
        &ws.root(),
        "code_definition",
        serde_json::json!({
            "symbols": ["sym_one", "sym_two", "sym_three", "missing_sym", "sym_four"]
        }),
    )
    .await
    .expect("batch code_definition runs");

    assert!(
        !res.is_error,
        "batch must succeed when at least one symbol resolves"
    );
    let text = text_of(&res);
    assert!(text.contains("=== [1/5] sym_one ==="), "{text}");
    assert!(text.contains("pub fn sym_one() -> i32 { 1 }"), "{text}");
    assert!(text.contains("=== [2/5] sym_two ==="), "{text}");
    assert!(text.contains("pub fn sym_two() -> i32 { 2 }"), "{text}");
    assert!(text.contains("=== [3/5] sym_three ==="), "{text}");
    assert!(text.contains("pub fn sym_three() -> i32 { 3 }"), "{text}");
    assert!(text.contains("=== [4/5] missing_sym ==="), "{text}");
    assert!(
        text.contains("Error: no symbol named `missing_sym`"),
        "{text}"
    );
    assert!(text.contains("=== [5/5] sym_four ==="), "{text}");
    assert!(text.contains("pub fn sym_four() -> i32 { 4 }"), "{text}");
    assert_eq!(
        sync_probes.lock().unwrap().len(),
        1,
        "all 5 symbols must share a single pooled session and workspace sync"
    );
}
