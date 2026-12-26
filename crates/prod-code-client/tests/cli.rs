/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! End-to-end integration tests for the `prod-code` CLI binary.
//!
//! Spawns `env!("CARGO_BIN_EXE_prod-code")` against an in-process mock gateway speaking the
//! wire protocol and asserts on stdout, stderr, exit codes, and output formats across all
//! subcommands and error conditions.

use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{
    ClusterResponse, ExecChunk, ExecExit, ExecMetric, HandshakeResponse, LoadedWorkspaceInfo,
    MetricsResponse, PROTOCOL_VERSION, PeerInfo, PlaceResponse, ProdCodeCodec, QueryMetric,
    ReadFileResponse, SearchHit, SearchResponse, ShadowHypothesisResult, ShadowRunResponse,
    StatusResponse, SyncProbeResponse, SyncResponse, WireMessage,
};
use prod_code_testkit::{Answer, ScriptedGateway, Workspace, answers};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::process::{Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::codec::Framed;

#[path = "cli/exec_routing.rs"]
mod exec_routing;
#[path = "cli/grep_routing.rs"]
mod grep_routing;
#[path = "cli/outline_paths.rs"]
mod outline_paths;
#[path = "cli/test_routing.rs"]
mod test_routing;
#[path = "cli/validate_baseline.rs"]
mod validate_baseline;

/// In-process mock gateway that supports all WireMessage variants and dispatches LSP methods.
pub struct MockGateway {
    pub addr: SocketAddr,
    pub calls: Arc<AtomicUsize>,
    pub initializes: Arc<AtomicUsize>,
    pub fail_exec: Arc<AtomicBool>,
    pub custom_exec: Arc<std::sync::Mutex<Option<Vec<u8>>>>,
    pub place_request_os: Arc<std::sync::Mutex<Vec<Option<String>>>>,
    pub place_request_active: Arc<std::sync::Mutex<Vec<Option<bool>>>>,
    pub supports_place_preview: Arc<AtomicBool>,
    pub reported_platform: Arc<std::sync::Mutex<Option<String>>>,
    pub detected_engines: Arc<std::sync::Mutex<Option<Vec<String>>>>,
    pub placement_target: Arc<std::sync::Mutex<Option<String>>>,
    pub notified_sessions: Arc<AtomicUsize>,
    pub reported_workspaces: Arc<std::sync::Mutex<Vec<LoadedWorkspaceInfo>>>,
    /// The host figures the status reports (#2290).
    pub host: Arc<std::sync::Mutex<prod_code_protocol::HostResources>>,
}

struct MockState {
    protocol_version: u32,
    lsp: Answer,
    calls: Arc<AtomicUsize>,
    initializes: Arc<AtomicUsize>,
    fail_exec: Arc<AtomicBool>,
    custom_exec: Arc<std::sync::Mutex<Option<Vec<u8>>>>,
    place_request_os: Arc<std::sync::Mutex<Vec<Option<String>>>>,
    place_request_active: Arc<std::sync::Mutex<Vec<Option<bool>>>>,
    supports_place_preview: Arc<AtomicBool>,
    reported_platform: Arc<std::sync::Mutex<Option<String>>>,
    detected_engines: Arc<std::sync::Mutex<Option<Vec<String>>>>,
    placement_target: Arc<std::sync::Mutex<Option<String>>>,
    notified_sessions: Arc<AtomicUsize>,
    reported_workspaces: Arc<std::sync::Mutex<Vec<LoadedWorkspaceInfo>>>,
    host: Arc<std::sync::Mutex<prod_code_protocol::HostResources>>,
}

impl MockGateway {
    pub async fn start<F>(answer_lsp: F) -> Self
    where
        F: Fn(&str, &serde_json::Value) -> serde_json::Value + Send + Sync + 'static,
    {
        Self::start_with_protocol_version(PROTOCOL_VERSION, answer_lsp).await
    }

    pub async fn start_with_protocol_version<F>(protocol_version: u32, answer_lsp: F) -> Self
    where
        F: Fn(&str, &serde_json::Value) -> serde_json::Value + Send + Sync + 'static,
    {
        let lsp_fn: Answer = Arc::new(answer_lsp);
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
        let addr = listener.local_addr().expect("local addr");
        let calls = Arc::new(AtomicUsize::new(0));
        let initializes = Arc::new(AtomicUsize::new(0));
        let fail_exec = Arc::new(AtomicBool::new(false));
        let custom_exec = Arc::new(std::sync::Mutex::new(None));
        let place_request_os = Arc::new(std::sync::Mutex::new(Vec::new()));
        let place_request_active = Arc::new(std::sync::Mutex::new(Vec::new()));
        let supports_place_preview = Arc::new(AtomicBool::new(true));
        let reported_platform = Arc::new(std::sync::Mutex::new(None));
        let detected_engines = Arc::new(std::sync::Mutex::new(None));
        let placement_target = Arc::new(std::sync::Mutex::new(None));
        let notified_sessions = Arc::new(AtomicUsize::new(0));
        let reported_workspaces = Arc::new(std::sync::Mutex::new(Vec::new()));
        let host = Arc::new(std::sync::Mutex::new(prod_code_protocol::HostResources {
            memory_available_bytes: Some(3 << 30),
            memory_total_bytes: Some(64 << 30),
            storage_free_millis: Some(412),
        }));

        let state = Arc::new(MockState {
            protocol_version,
            lsp: lsp_fn,
            calls: Arc::clone(&calls),
            initializes: Arc::clone(&initializes),
            fail_exec: Arc::clone(&fail_exec),
            custom_exec: Arc::clone(&custom_exec),
            place_request_os: Arc::clone(&place_request_os),
            place_request_active: Arc::clone(&place_request_active),
            supports_place_preview: Arc::clone(&supports_place_preview),
            reported_platform: Arc::clone(&reported_platform),
            detected_engines: Arc::clone(&detected_engines),
            placement_target: Arc::clone(&placement_target),
            notified_sessions: Arc::clone(&notified_sessions),
            reported_workspaces: Arc::clone(&reported_workspaces),
            host: Arc::clone(&host),
        });

        tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    return;
                };
                let state = Arc::clone(&state);

                tokio::spawn(async move {
                    let _ = handle_client(socket, addr, state).await;
                });
            }
        });

        Self {
            addr,
            calls,
            initializes,
            fail_exec,
            custom_exec,
            place_request_os,
            place_request_active,
            supports_place_preview,
            reported_platform,
            detected_engines,
            placement_target,
            notified_sessions,
            reported_workspaces,
            host,
        }
    }
}

async fn handle_client(
    socket: TcpStream,
    local_addr: SocketAddr,
    state: Arc<MockState>,
) -> anyhow::Result<()> {
    let mut framed = Framed::new(socket, ProdCodeCodec::new());
    while let Some(msg_res) = framed.next().await {
        let msg = match msg_res {
            Ok(m) => m,
            Err(_) => break,
        };
        match msg {
            WireMessage::SyncProbeRequest(req) => {
                framed
                    .send(WireMessage::SyncProbeResponse(SyncProbeResponse {
                        server_workspace_root: req.client_workspace_root,
                        seeded: false,
                        files_deleted: 0,
                        missing: Vec::new(),
                    }))
                    .await?;
            }
            WireMessage::SyncRequest(req) => {
                framed
                    .send(WireMessage::SyncResponse(SyncResponse {
                        server_workspace_root: req.client_workspace_root,
                        files_updated: 0,
                        files_deleted: 0,
                        bytes_transferred: 0,
                        duration_ms: 1,
                        workspace_was_fresh: false,
                        stale_paths: Vec::new(),
                    }))
                    .await?;
            }
            WireMessage::HandshakeRequest(req) => {
                framed
                    .send(WireMessage::HandshakeResponse(HandshakeResponse {
                        protocol_version: state.protocol_version,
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
            WireMessage::ClusterRequest => {
                let workspaces = state.reported_workspaces.lock().unwrap().clone();
                let detected_engines = state
                    .detected_engines
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or_else(|| vec!["rust (rust-analyzer)".to_string()]);
                framed
                    .send(WireMessage::ClusterResponse(ClusterResponse {
                        this_node: local_addr.to_string(),
                        nodes: vec![PeerInfo {
                            addr: local_addr.to_string(),
                            status: StatusResponse {
                                server_pid: std::process::id(),
                                uptime_seconds: 3600,
                                active_sessions: 1,
                                loaded_workspaces: 1,
                                detected_engines,
                                memory_rss_bytes: Some(1024 * 1024 * 128),
                                total_queries: 10,
                                active_queries: 0,
                                load_average_millis: Some(100),
                                cpu_count: Some(8),
                                platform: None,
                                running_commands: Vec::new(),
                                host: Default::default(),
                                version: None,
                                git_commit: None,
                                workspace_indexes: Vec::new(),
                            },
                            last_seen_secs: 0,
                            workspaces,
                            alive: true,
                        }],
                    }))
                    .await?;
            }
            WireMessage::PlaceRequest(req) => {
                state.place_request_os.lock().unwrap().push(req.os.clone());
                state
                    .place_request_active
                    .lock()
                    .unwrap()
                    .push(Some(req.rebalance_active));
                let target = state
                    .placement_target
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or_else(|| local_addr.to_string());
                framed
                    .send(WireMessage::PlaceResponse(PlaceResponse {
                        node: Some(target),
                        reason: if req.rebalance_active {
                            "rebalanced to local mock".to_string()
                        } else {
                            "placed on local mock".to_string()
                        },
                        notified_sessions: state.notified_sessions.load(Ordering::SeqCst),
                    }))
                    .await?;
            }
            WireMessage::PlacePreviewRequest(req) => {
                if !state.supports_place_preview.load(Ordering::SeqCst) {
                    return Ok(());
                }
                state.place_request_os.lock().unwrap().push(req.os.clone());
                state.place_request_active.lock().unwrap().push(None);
                let target = state
                    .placement_target
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or_else(|| local_addr.to_string());
                framed
                    .send(WireMessage::PlacePreviewResponse(PlaceResponse {
                        node: Some(target),
                        reason: "preview to local mock".to_string(),
                        notified_sessions: 0,
                    }))
                    .await?;
            }
            WireMessage::StatusRequest => {
                let platform = state.reported_platform.lock().unwrap().clone();
                let host = state.host.lock().unwrap().clone();
                let detected_engines = state
                    .detected_engines
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or_else(|| {
                        vec![
                            "rust".to_string(),
                            "go".to_string(),
                            "typescript".to_string(),
                        ]
                    });
                framed
                    .send(WireMessage::StatusResponse(StatusResponse {
                        server_pid: std::process::id(),
                        uptime_seconds: 7265,
                        active_sessions: 2,
                        loaded_workspaces: 1,
                        // A single node is refused for an engine it does not list (#1067).
                        detected_engines,
                        memory_rss_bytes: Some(1024 * 1024 * 64),
                        total_queries: 42,
                        active_queries: 0,
                        load_average_millis: Some(200),
                        cpu_count: Some(4),
                        platform,
                        running_commands: vec![prod_code_protocol::RunningCommand {
                            workspace: "test-ws--wt-1a2b".to_string(),
                            command: "cargo test --workspace".to_string(),
                            running_seconds: 125,
                        }],
                        host,
                        version: None,
                        git_commit: None,
                        workspace_indexes: Vec::new(),
                    }))
                    .await?;
            }
            WireMessage::MetricsRequest(req) => {
                framed
                    .send(WireMessage::MetricsResponse(MetricsResponse {
                        node: local_addr.to_string(),
                        since_secs: req.since_secs,
                        events_in_memory: 5,
                        queries: vec![QueryMetric {
                            agent: "cli".to_string(),
                            host: "localhost".to_string(),
                            workspace: "test-ws".to_string(),
                            method: "textDocument/hover".to_string(),
                            count: 10,
                            errors: 0,
                            p50_ms: 1,
                            p95_ms: 3,
                            max_ms: 5,
                            before_ready: 4,
                            empty_before_ready: 3,
                            times: Vec::new(),
                        }],
                        execs: vec![ExecMetric {
                            agent: "cli".to_string(),
                            host: "localhost".to_string(),
                            workspace: "test-ws".to_string(),
                            command: "cargo test".to_string(),
                            count: 2,
                            failures: 0,
                            total_ms: 300,
                        }],
                        sync_rounds: 1,
                        sync_files: 3,
                        sync_bytes: 2048,
                        snapshots: Vec::new(),
                        inventory: None,
                    }))
                    .await?;
            }
            WireMessage::PullFileRequest(req) => {
                let bytes = b"pub fn mocked_remote_source() {}\n".to_vec();
                framed
                    .send(WireMessage::PullFileResponse(
                        prod_code_protocol::PullFileResponse {
                            server_workspace_root: "/remote/test-copy".into(),
                            offset: req.offset,
                            total_bytes: bytes.len() as u64,
                            file: ReadFileResponse {
                                path: req.path,
                                content: Some(bytes),
                                truncated: false,
                                is_executable: Some(false),
                                error: None,
                            },
                        },
                    ))
                    .await?;
            }
            WireMessage::ReadFileRequest(req) => {
                framed
                    .send(WireMessage::ReadFileResponse(ReadFileResponse {
                        path: req.path,
                        content: Some(b"pub fn mocked_remote_source() {}\n".to_vec()),
                        truncated: false,
                        is_executable: Some(false),
                        error: None,
                    }))
                    .await?;
            }
            WireMessage::ExecRequest(req) => {
                let custom = state.custom_exec.lock().unwrap().clone();
                if let Some(stdout) = custom {
                    framed
                        .send(WireMessage::ExecChunk(ExecChunk {
                            stderr: false,
                            data: Some(stdout),
                        }))
                        .await?;
                    framed
                        .send(WireMessage::ExecExit(ExecExit {
                            exit_code: Some(101),
                            duration_ms: 10,
                            server_workspace_root: req.client_workspace_root,
                            timed_out: false,
                            error: None,
                            usage: None,
                            platform: None,
                        }))
                        .await?;
                } else if state.fail_exec.load(Ordering::Relaxed) {
                    framed
                        .send(WireMessage::ExecChunk(ExecChunk {
                            stderr: true,
                            data: Some(b"error: failed to compile\n".to_vec()),
                        }))
                        .await?;
                    framed
                        .send(WireMessage::ExecExit(ExecExit {
                            exit_code: Some(1),
                            duration_ms: 10,
                            server_workspace_root: req.client_workspace_root,
                            timed_out: false,
                            error: None,
                            usage: None,
                            platform: None,
                        }))
                        .await?;
                } else {
                    // A variable the test set comes back as a passing test named after it.
                    let mut stdout = String::new();
                    for (key, value) in req.env.iter().filter(|(k, _)| k.starts_with("ECHO_")) {
                        stdout.push_str(&format!("test {key}={value} ... ok\n"));
                    }
                    stdout.push_str("test result: ok. 1 passed; 0 failed\n");
                    framed
                        .send(WireMessage::ExecChunk(ExecChunk {
                            stderr: false,
                            data: Some(stdout.into_bytes()),
                        }))
                        .await?;
                    framed
                        .send(WireMessage::ExecExit(ExecExit {
                            exit_code: Some(0),
                            duration_ms: 10,
                            server_workspace_root: req.client_workspace_root,
                            timed_out: false,
                            error: None,
                            usage: Some(prod_code_protocol::ExecUsage {
                                cpu_user_ms: 1500,
                                cpu_sys_ms: 200,
                                max_rss_kb: 10240,
                            }),
                            platform: Some("linux x86_64".to_string()),
                        }))
                        .await?;
                }
            }
            WireMessage::SearchRequest(req) => {
                framed
                    .send(WireMessage::SearchResponse(SearchResponse {
                        server_workspace_root: req.client_workspace_root,
                        hits: vec![SearchHit {
                            file: "src/lib.rs".to_string(),
                            line: 1,
                            kind: "function".to_string(),
                            name: "foo".to_string(),
                            container: None,
                            signature: "pub fn foo()".to_string(),
                            doc: "Doc comment for foo".to_string(),
                            score: None,
                            rank_reasons: None,
                        }],
                        indexed_files: 1,
                        indexed_declarations: 1,
                        took_ms: 5,
                        error: None,
                        dense: None,
                        graph_fused: None,
                        file_search_notes: req.files.then(Vec::new),
                        skipped_languages: Vec::new(),
                    }))
                    .await?;
            }
            WireMessage::ShadowRunRequest(req) => {
                framed
                    .send(WireMessage::ShadowRunResponse(ShadowRunResponse {
                        server_workspace_root: req.client_workspace_root,
                        mode: "overlay".to_string(),
                        results: req
                            .hypotheses
                            .into_iter()
                            .map(|hypothesis| {
                                // `long` fails with a summary at the start of a long output,
                                // and says how much of it the client asked the node to keep.
                                let (exit_code, output) = if hypothesis.name == "long" {
                                    let kept = req.tail_bytes;
                                    let text = format!(
                                        "SUMMARY-START kept={kept}\n{}\nend\n",
                                        "x".repeat(9000)
                                    );
                                    (1, text.into_bytes())
                                } else {
                                    (0, b"all 5 tests passed\n".to_vec())
                                };
                                ShadowHypothesisResult {
                                    name: hypothesis.name,
                                    exit_code: Some(exit_code),
                                    duration_ms: 15,
                                    timed_out: false,
                                    error: None,
                                    output_len: output.len() as u64,
                                    output_tail: Some(output),
                                }
                            })
                            .collect(),
                        error: None,
                    }))
                    .await?;
            }
            WireMessage::LspPayload(json) => {
                let Ok(value) = serde_json::from_str::<serde_json::Value>(&json) else {
                    continue;
                };
                let Some(id) = value.get("id").cloned() else {
                    continue; // notification: initialized, didOpen, etc.
                };
                let method = value.get("method").and_then(|m| m.as_str()).unwrap_or("");
                let params = value
                    .get("params")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                let result = if method == "initialize" {
                    state.initializes.fetch_add(1, Ordering::Relaxed);
                    serde_json::json!({
                        "capabilities": {
                            "hoverProvider": true,
                            "definitionProvider": true,
                            "documentSymbolProvider": true,
                            "referencesProvider": true
                        }
                    })
                } else {
                    state.calls.fetch_add(1, Ordering::Relaxed);
                    (state.lsp)(method, &params)
                };
                let response = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": result
                });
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

fn make_workspace() -> Workspace {
    Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "pub struct Order {\n    pub order_id: String,\n}\n\npub fn calculate() -> i32 {\n    42\n}\n",
        ),
    ])
}

async fn run_cli(ws: &Workspace, remote: SocketAddr, args: &[&str]) -> Output {
    run_cli_with_remotes(ws, &[remote], args).await
}

async fn run_cli_with_remotes(ws: &Workspace, remotes: &[SocketAddr], args: &[&str]) -> Output {
    let remote_spec = remotes
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",");
    tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .arg("--remote")
        .arg(&remote_spec)
        .args(args)
        .env("PROD_CODE_REMOTE", &remote_spec)
        .env("HOME", ws.root())
        .current_dir(ws.root())
        .output()
        .await
        .expect("run prod-code")
}

async fn run_cli_with_stdin(
    ws: &Workspace,
    remote: SocketAddr,
    args: &[&str],
    input: &[u8],
) -> Output {
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .arg("--remote")
        .arg(remote.to_string())
        .args(args)
        .env("PROD_CODE_REMOTE", remote.to_string())
        .env("HOME", ws.root())
        .current_dir(ws.root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn prod-code");

    if let Some(mut stdin) = child.stdin.take() {
        use tokio::io::AsyncWriteExt;
        let _ = stdin.write_all(input).await;
        drop(stdin);
    }
    child.wait_with_output().await.expect("wait prod-code")
}

fn stdout_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).to_string()
}

#[tokio::test]
async fn cli_reports_status_and_health_from_gateway() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;
    let out = run_cli(&ws, gw.addr, &["status"]).await;
    assert!(out.status.success());
    let stdout = stdout_of(&out);
    assert!(stdout.contains("prod-code Remote Code Intelligence Gateway"));
    assert!(stdout.contains("Server PID:"));
    // A host short of memory says so, and why (#396).
    assert!(
        stdout.contains("Host Resources:    memory 95% used, disk 41% free"),
        "{stdout}"
    );
    assert!(
        stdout.contains(
            "Status:            SHORT (memory 95% used): new workspaces go to other nodes"
        ),
        "{stdout}"
    );
    // A build running on the node is shown, so the node is not taken for idle (#273).
    assert!(stdout.contains("Running Commands:  1"), "{stdout}");
    assert!(
        stdout.contains("  • test-ws--wt-1a2b  2m 5s  cargo test --workspace"),
        "{stdout}"
    );
}

#[tokio::test]
async fn cli_reports_cluster_membership_and_placement() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;
    let out = run_cli(&ws, gw.addr, &["cluster"]).await;
    assert!(out.status.success());
    let stdout = stdout_of(&out);
    assert!(stdout.contains("prod-code cluster"));
    assert!(stdout.contains("UP"));
    assert!(
        stdout.contains("host: memory 95% used, disk 41% free — short, takes no new workspaces"),
        "{stdout}"
    );
}

/// Disk short of 5% free takes no new workspace; 5% to 10% is a soft warning that does not say
/// so; the same cluster output shows both (#2290).
#[tokio::test]
async fn cli_cluster_labels_short_disk_and_soft_disk_warning_apart() {
    let ws = make_workspace();
    let short = MockGateway::start(|_, _| serde_json::Value::Null).await;
    let soft = MockGateway::start(|_, _| serde_json::Value::Null).await;
    let roomy_memory = prod_code_protocol::HostResources {
        memory_available_bytes: Some(40 << 30),
        memory_total_bytes: Some(64 << 30),
        storage_free_millis: None,
    };
    *short.host.lock().unwrap() = prod_code_protocol::HostResources {
        storage_free_millis: Some(40),
        ..roomy_memory.clone()
    };
    *soft.host.lock().unwrap() = prod_code_protocol::HostResources {
        storage_free_millis: Some(70),
        ..roomy_memory
    };
    let out = run_cli_with_remotes(&ws, &[short.addr, soft.addr], &["cluster"]).await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let stdout = stdout_of(&out);
    assert!(
        stdout.contains("host: memory 37% used, disk 4% free — short, takes no new workspaces"),
        "{stdout}"
    );
    let soft_line = stdout
        .lines()
        .find(|l| l.contains("disk 7% free"))
        .unwrap_or_else(|| panic!("no 7% line: {stdout}"));
    assert!(soft_line.contains("soft disk warning"), "{soft_line}");
    assert!(
        !soft_line.contains("takes no new workspaces"),
        "{soft_line}"
    );
}

/// `status --json` is the gateway's status as it sent it, with the address, the round trip and
/// the health verdict (#398).
#[tokio::test]
async fn cli_reports_status_as_json() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;
    let out = run_cli(&ws, gw.addr, &["status", "--json"]).await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let snapshot: serde_json::Value =
        serde_json::from_str(&stdout_of(&out)).expect("status --json is one JSON object");
    assert_eq!(snapshot["remote"], gw.addr.to_string());
    assert!(snapshot["rtt_ms"].as_f64().is_some(), "{snapshot}");
    assert_eq!(snapshot["uptime_seconds"], 7265);
    assert_eq!(
        snapshot["running_commands"][0]["command"],
        "cargo test --workspace"
    );
    assert_eq!(snapshot["host"]["storage_free_millis"], 412);
    assert_eq!(snapshot["healthy"], false);
    assert_eq!(snapshot["pressure"], "memory 95% used");
}

/// Cluster JSON reports each configured worker and the checkout placement (#398).
#[tokio::test]
async fn cli_reports_cluster_as_json() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;
    let out = run_cli(&ws, gw.addr, &["cluster", "--json"]).await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let snapshot: serde_json::Value =
        serde_json::from_str(&stdout_of(&out)).expect("cluster --json is one JSON object");
    assert!(snapshot.get("gossip").is_none(), "{snapshot}");
    let node = &snapshot["nodes"][0];
    assert_eq!(node["remote"], gw.addr.to_string());
    assert_eq!(node["up"], true);
    assert_eq!(node["healthy"], false);
    assert_eq!(node["detected_engines"][1], "go");
    assert!(snapshot["workspace"].is_string(), "{snapshot}");
    assert_eq!(snapshot["home"], gw.addr.to_string());
}

#[tokio::test]
async fn cli_rebalances_cluster_workload_and_reports_as_json() {
    let ws = Workspace::new(&[
        ("go.mod", "module example.com/cgo-rebalance\n\ngo 1.20\n"),
        (
            "cgo.go",
            "package main\n/*\n#cgo LDFLAGS: -framework Cocoa\n*/\nimport \"C\"\nfunc main() {}\n",
        ),
    ]);
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;
    *gw.reported_platform.lock().unwrap() = Some("macos aarch64".to_string());
    gw.notified_sessions.store(2, Ordering::SeqCst);
    let out = run_cli(&ws, gw.addr, &["cluster", "--rebalance", "--json"]).await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let snapshot: serde_json::Value = serde_json::from_str(&stdout_of(&out))
        .expect("cluster --rebalance --json is one JSON object");
    assert!(snapshot["rebalanced"].is_object(), "{snapshot}");
    assert_eq!(snapshot["rebalanced"]["target"], gw.addr.to_string());
    assert_eq!(snapshot["rebalanced"]["notified_sessions"], 2);
    assert!(
        snapshot["rebalanced"]["reason"]
            .as_str()
            .unwrap()
            .contains("rebalanced to local mock")
    );

    let out_text = run_cli(&ws, gw.addr, &["cluster", "--rebalance"]).await;
    assert!(out_text.status.success(), "{}", stderr_of(&out_text));
    assert!(stdout_of(&out_text).contains("2 active session(s) notified"));
    assert!(stdout_of(&out_text).contains("completion is not confirmed"));
    assert_eq!(
        *gw.place_request_os.lock().unwrap(),
        vec![
            Some("macos".to_string()),
            Some("macos".to_string()),
            Some("macos".to_string()),
            Some("macos".to_string())
        ]
    );
    assert_eq!(
        *gw.place_request_active.lock().unwrap(),
        vec![None, Some(true), None, Some(true)]
    );
}

#[tokio::test]
async fn cli_rebalance_contacts_each_active_workspace_holder_after_a_non_holder_seed() {
    let ws = Workspace::new(&[(
        "Cargo.toml",
        "[package]\nname='rebalance'\nversion='0.1.0'\nedition='2021'\n",
    )]);
    let gateways = vec![
        MockGateway::start(|_, _| serde_json::Value::Null).await,
        MockGateway::start(|_, _| serde_json::Value::Null).await,
        MockGateway::start(|_, _| serde_json::Value::Null).await,
    ];
    let identity = prod_code_mcp::sync::workspace_identity(&ws.root());
    let workspace_name = identity.base.unwrap_or(identity.name);
    let addresses = gateways
        .iter()
        .map(|gateway| gateway.addr)
        .collect::<Vec<_>>();
    let order = prod_code_mcp::cluster::rendezvous_order(&addresses, &workspace_name);
    let seed = gateways
        .iter()
        .find(|gateway| gateway.addr == order[0])
        .unwrap();
    let holders = order[1..]
        .iter()
        .map(|addr| {
            gateways
                .iter()
                .find(|gateway| gateway.addr == *addr)
                .unwrap()
        })
        .collect::<Vec<_>>();
    for gateway in &gateways {
        *gateway.placement_target.lock().unwrap() = Some(seed.addr.to_string());
    }
    for (index, holder) in holders.iter().enumerate() {
        let sessions = index + 2;
        holder.notified_sessions.store(sessions, Ordering::SeqCst);
        *holder.reported_workspaces.lock().unwrap() = vec![LoadedWorkspaceInfo {
            name: workspace_name.clone(),
            engine: "rust".to_string(),
            sessions,
        }];
    }

    let out = run_cli_with_remotes(&ws, &addresses, &["cluster", "--rebalance", "--json"]).await;
    assert!(out.status.success(), "{}", stderr_of(&out));

    assert_eq!(
        *seed.place_request_active.lock().unwrap(),
        Vec::<Option<bool>>::new(),
        "the non-holder seed should not receive a local migration request"
    );
    for holder in &holders {
        assert_eq!(
            *holder.place_request_active.lock().unwrap(),
            vec![None, Some(true)],
            "each active holder must receive its own rebalance request; stdout={} stderr={}",
            stdout_of(&out),
            stderr_of(&out)
        );
    }
    let snapshot: serde_json::Value = serde_json::from_str(&stdout_of(&out)).unwrap();
    assert_eq!(snapshot["rebalanced"]["target"], seed.addr.to_string());
    assert_eq!(snapshot["rebalanced"]["notified_sessions"], 5);
    assert_eq!(snapshot["rebalanced"]["completion_confirmed"], false);
}

#[tokio::test]
async fn cli_does_not_cache_or_report_a_linux_rebalance_for_macos_cgo() {
    let ws = Workspace::new(&[
        ("go.mod", "module example.com/cgo-rebalance\n\ngo 1.20\n"),
        (
            "cgo.go",
            "package main\n/*\n#cgo LDFLAGS: -framework Cocoa\n*/\nimport \"C\"\nfunc main() {}\n",
        ),
    ]);
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;
    *gw.reported_platform.lock().unwrap() = Some("linux x86_64".to_string());

    let out = run_cli(&ws, gw.addr, &["cluster", "--rebalance", "--json"]).await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let snapshot: serde_json::Value = serde_json::from_str(&stdout_of(&out)).unwrap();
    assert!(snapshot["rebalanced"].is_null(), "{snapshot}");
    assert!(snapshot["placed_on"].is_null(), "{snapshot}");
    assert_eq!(
        *gw.place_request_os.lock().unwrap(),
        vec![Some("macos".to_string())]
    );
    assert_eq!(*gw.place_request_active.lock().unwrap(), vec![None]);
}

#[tokio::test]
async fn cli_does_not_active_rebalance_through_a_gateway_without_preview_support() {
    let ws = Workspace::new(&[
        ("go.mod", "module example.com/cgo-rebalance\n\ngo 1.20\n"),
        (
            "cgo.go",
            "package main\n/*\n#cgo LDFLAGS: -framework Cocoa\n*/\nimport \"C\"\nfunc main() {}\n",
        ),
    ]);
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;
    gw.supports_place_preview.store(false, Ordering::SeqCst);

    let out = run_cli(&ws, gw.addr, &["cluster", "--rebalance", "--json"]).await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let snapshot: serde_json::Value = serde_json::from_str(&stdout_of(&out)).unwrap();
    assert!(snapshot["rebalanced"].is_null(), "{snapshot}");
    assert!(snapshot["placed_on"].is_null(), "{snapshot}");
    assert!(gw.place_request_os.lock().unwrap().is_empty());
    assert!(gw.place_request_active.lock().unwrap().is_empty());
}

#[tokio::test]
async fn cli_reports_metrics_in_human_readable_and_json_formats() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out_text = run_cli(&ws, gw.addr, &["metrics"]).await;
    assert!(out_text.status.success());
    assert!(stdout_of(&out_text).contains("prod-code usage"));

    let out_json = run_cli(&ws, gw.addr, &["metrics", "--json"]).await;
    assert!(out_json.status.success());
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout_of(&out_json)).expect("metrics json parse");
    assert!(parsed.is_array());
}

/// Metrics need no node for the current checkout: a macOS-only checkout that the only (Linux)
/// node cannot take still gets them (#1493).
#[tokio::test]
async fn metrics_are_shown_when_the_checkout_cannot_be_placed() {
    let ws = Workspace::new(&[
        ("go.mod", "module example.com/cgo-metrics\n\ngo 1.20\n"),
        (
            "cgo.go",
            "package main\n/*\n#cgo LDFLAGS: -framework Cocoa\n*/\nimport \"C\"\nfunc main() {}\n",
        ),
    ]);
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;
    *gw.reported_platform.lock().unwrap() = Some("linux x86_64".to_string());

    let out = run_cli(&ws, gw.addr, &["metrics", "--json"]).await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout_of(&out)).expect("metrics json parse");
    assert!(parsed.is_array(), "{parsed}");
}

#[tokio::test]
async fn cli_syncs_workspace_delta_to_gateway() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out = run_cli(&ws, gw.addr, &["sync"]).await;
    assert!(out.status.success());
    let stdout = stdout_of(&out);
    assert!(stdout.contains("prod-code Fast-Sync Completed"));
    assert!(stdout.contains("Status:            SYNCHRONIZED"));

    let out_sub = run_cli(&ws, gw.addr, &["sync", "src/lib.rs"]).await;
    assert!(out_sub.status.success());
    assert!(stdout_of(&out_sub).contains("SYNCHRONIZED"));
}

#[tokio::test]
async fn cli_pulls_files_from_gateway() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out = run_cli(&ws, gw.addr, &["pull", "src/lib.rs"]).await;
    assert!(out.status.success());
    let stdout = stdout_of(&out);
    assert!(stdout.contains("Successfully pulled 1 file(s) from gateway"));

    let content = std::fs::read_to_string(ws.path("src/lib.rs")).unwrap();
    assert_eq!(content, "pub fn mocked_remote_source() {}\n");

    let out_sync_pull = run_cli(&ws, gw.addr, &["sync", "--pull", "src/lib.rs"]).await;
    assert!(out_sync_pull.status.success());
    assert!(stdout_of(&out_sync_pull).contains("Successfully pulled 1 file(s) from gateway"));
}

#[tokio::test]
async fn cli_resolves_definition_location_and_reports_when_none_found() {
    let ws = make_workspace();
    let path = ws.path("src/lib.rs");
    let p1 = path.clone();

    let gw = MockGateway::start(move |method, _| match method {
        "textDocument/definition" => answers::locations(&p1, &[(1, 12)]),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(&ws, gw.addr, &["def", "src/lib.rs", "1", "12"]).await;
    assert!(out.status.success());
    let def_stdout = stdout_of(&out);
    assert!(def_stdout.contains("📍 Definition:"), "{def_stdout}");
    assert!(
        def_stdout.contains("pub struct Order"),
        "expected default def output to include definition body (#1121): {def_stdout}"
    );

    let out_no_body = run_cli(&ws, gw.addr, &["def", "--no-body", "src/lib.rs", "1", "12"]).await;
    assert!(out_no_body.status.success());
    let no_body_stdout = stdout_of(&out_no_body);
    assert!(
        no_body_stdout.contains("📍 Definition:") && !no_body_stdout.contains("pub struct Order"),
        "expected --no-body to omit body (#1121): {no_body_stdout}"
    );

    let gw_empty = MockGateway::start(|method, _| match method {
        "textDocument/definition" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    })
    .await;

    let out_empty = run_cli(&ws, gw_empty.addr, &["def", "src/lib.rs", "1", "5"]).await;
    assert!(!out_empty.status.success());
    assert!(stderr_of(&out_empty).contains("no definition found"));
}

#[tokio::test]
async fn cli_renders_hover_markdown_contents() {
    let ws = make_workspace();
    let gw = MockGateway::start(|method, _| match method {
        "textDocument/hover" => answers::hover("### Order\nRepresents a trade order."),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(&ws, gw.addr, &["hover", "src/lib.rs", "1", "12"]).await;
    assert!(out.status.success());
    assert!(stdout_of(&out).contains("Represents a trade order."));
}

#[tokio::test]
async fn scripted_gateway_answers_hover_query() {
    let ws = make_workspace();
    let gateway = ScriptedGateway::start(|method, _params| match method {
        "textDocument/hover" => answers::hover("hover via scripted gateway"),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(&ws, gateway.addr(), &["hover", "src/lib.rs", "1", "5"]).await;
    assert!(out.status.success());
    assert!(stdout_of(&out).contains("hover via scripted gateway"));
}

#[tokio::test]
async fn cli_hover_blank_contents_returns_typed_error() {
    let ws = make_workspace();
    let gw = MockGateway::start(|method, _| match method {
        "textDocument/hover" => {
            serde_json::json!({ "contents": { "kind": "markdown", "value": "   \n  " } })
        }
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(&ws, gw.addr, &["hover", "src/lib.rs", "1", "12"]).await;
    assert!(!out.status.success());
    assert!(stderr_of(&out).contains("no hover information found"));
}

#[tokio::test]
async fn cli_hover_empty_array_contents_returns_typed_error() {
    let ws = make_workspace();
    let gw = MockGateway::start(|method, _| match method {
        "textDocument/hover" => serde_json::json!({ "contents": [] }),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(&ws, gw.addr, &["hover", "src/lib.rs", "1", "12"]).await;
    assert!(!out.status.success());
    assert!(stderr_of(&out).contains("no hover information found"));
}

#[tokio::test]
async fn cli_hover_null_returns_typed_error_not_null() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out = run_cli(&ws, gw.addr, &["hover", "src/lib.rs", "1", "12"]).await;
    assert!(!out.status.success());
    let stdout = stdout_of(&out);
    let stderr = stderr_of(&out);
    assert!(
        !stdout.contains("null"),
        "stdout must not print null: {stdout}"
    );
    assert!(stderr.contains("no hover information found"), "{stderr}");
}

#[tokio::test]
async fn cli_definition_null_returns_typed_error_not_null() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let fallback = run_cli(&ws, gw.addr, &["def", "src/lib.rs", "1", "12"]).await;
    assert!(fallback.status.success(), "{}", stderr_of(&fallback));
    assert!(
        stdout_of(&fallback).contains("Order"),
        "{}",
        stdout_of(&fallback)
    );
    std::fs::write(ws.root().join("src/empty.rs"), "// No declaration here.\n").unwrap();
    let out = run_cli(&ws, gw.addr, &["def", "src/empty.rs", "1", "1"]).await;
    assert!(!out.status.success());
    let stdout = stdout_of(&out);
    let stderr = stderr_of(&out);
    assert!(
        !stdout.contains("null"),
        "stdout must not print null: {stdout}"
    );
    assert!(stderr.contains("no definition found"), "{stderr}");
}

#[tokio::test]
async fn cli_finds_references_and_reports_when_none_found() {
    let ws = make_workspace();
    let path = ws.path("src/lib.rs");
    let p = path.clone();

    let gw = MockGateway::start(move |method, _| match method {
        "textDocument/references" => answers::locations(&p, &[(1, 12), (5, 8)]),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(&ws, gw.addr, &["refs", "src/lib.rs", "1", "12"]).await;
    assert!(out.status.success());
    let refs_stdout = stdout_of(&out);
    assert!(
        refs_stdout.contains("Found 2 reference(s):"),
        "{refs_stdout}"
    );
    assert!(
        refs_stdout.contains(":1:12 [in Order]") && refs_stdout.contains(":5:8 [in calculate]"),
        "expected enclosing symbol annotation (#1122): {refs_stdout}"
    );

    let out_ctx = run_cli(&ws, gw.addr, &["refs", "-C", "1", "src/lib.rs", "1", "12"]).await;
    assert!(out_ctx.status.success());
    let ctx_stdout = stdout_of(&out_ctx);
    assert!(
        ctx_stdout.contains(">   1 | pub struct Order {")
            && ctx_stdout.contains("  2 |     pub order_id: String,"),
        "expected -C 1 context lines (#1122): {ctx_stdout}"
    );

    let gw_empty = MockGateway::start(|method, _| match method {
        "textDocument/references" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    })
    .await;

    let out_empty = run_cli(&ws, gw_empty.addr, &["refs", "src/lib.rs", "1", "12"]).await;
    assert_eq!(out_empty.status.code(), Some(1));
    assert!(stdout_of(&out_empty).contains("No references found."));
}

#[tokio::test]
async fn cli_refs_at_a_position_on_no_name_is_an_error() {
    let ws = make_workspace();
    let gw = MockGateway::start(|method, _| match method {
        "textDocument/references" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    })
    .await;

    // Line 3 of the fixture is the struct's closing brace.
    let out = run_cli(&ws, gw.addr, &["refs", "src/lib.rs", "3", "1"]).await;
    let text = format!(
        "{}{}",
        stdout_of(&out),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!out.status.success(), "{text}");
    assert!(text.contains("src/lib.rs:3:1 is on no name"), "{text}");
    assert!(!text.contains("No references found"), "{text}");
}

#[tokio::test]
async fn cli_lists_incoming_callers_and_handles_none_found() {
    let ws = make_workspace();
    let path = ws.path("src/lib.rs");
    let p = path.clone();

    let gw = MockGateway::start(move |method, _| match method {
        "textDocument/prepareCallHierarchy" => serde_json::json!([{
            "name": "calculate",
            "kind": 12,
            "uri": format!("file://{}", p.display()),
            "range": { "start": { "line": 4, "character": 0 }, "end": { "line": 6, "character": 1 } },
            "selectionRange": { "start": { "line": 4, "character": 7 }, "end": { "line": 4, "character": 16 } }
        }]),
        "callHierarchy/incomingCalls" => serde_json::json!([{
            "from": {
                "name": "main",
                "kind": 12,
                "uri": format!("file://{}", p.display()),
                "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 2, "character": 1 } },
                "selectionRange": { "start": { "line": 0, "character": 7 }, "end": { "line": 0, "character": 11 } }
            },
            "fromRanges": [{ "start": { "line": 1, "character": 4 }, "end": { "line": 1, "character": 13 } }]
        }]),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(&ws, gw.addr, &["callers", "src/lib.rs", "5", "8"]).await;
    assert!(out.status.success());
    let stdout = stdout_of(&out);
    assert!(stdout.contains("`calculate`: 1 caller(s)"));
    assert!(stdout.contains("main"));

    let gw_empty = MockGateway::start(|method, _| match method {
        "textDocument/prepareCallHierarchy" => serde_json::json!([{
            "name": "calculate",
            "kind": 12,
            "uri": "file:///src/lib.rs",
            "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 1, "character": 1 } },
            "selectionRange": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } }
        }]),
        "callHierarchy/incomingCalls" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    })
    .await;

    let out_empty = run_cli(&ws, gw_empty.addr, &["callers", "src/lib.rs", "5", "8"]).await;
    assert!(out_empty.status.success());
    assert!(stdout_of(&out_empty).contains("no callers found."));
}

#[tokio::test]
async fn cli_lists_outgoing_callees_and_handles_none_found() {
    let ws = make_workspace();
    let path = ws.path("src/lib.rs");
    let p = path.clone();

    let gw = MockGateway::start(move |method, _| match method {
        "textDocument/prepareCallHierarchy" => serde_json::json!([{
            "name": "calculate",
            "kind": 12,
            "uri": format!("file://{}", p.display()),
            "range": { "start": { "line": 4, "character": 0 }, "end": { "line": 6, "character": 1 } },
            "selectionRange": { "start": { "line": 4, "character": 7 }, "end": { "line": 4, "character": 16 } }
        }]),
        "callHierarchy/outgoingCalls" => serde_json::json!([{
            "to": {
                "name": "helper",
                "kind": 12,
                "uri": format!("file://{}", p.display()),
                "range": { "start": { "line": 8, "character": 0 }, "end": { "line": 10, "character": 1 } },
                "selectionRange": { "start": { "line": 8, "character": 3 }, "end": { "line": 8, "character": 9 } }
            },
            "fromRanges": [{ "start": { "line": 5, "character": 4 }, "end": { "line": 5, "character": 10 } }]
        }]),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(&ws, gw.addr, &["callees", "src/lib.rs", "5", "8"]).await;
    assert!(out.status.success());
    let stdout = stdout_of(&out);
    assert!(stdout.contains("`calculate`: 1 callee(s)"));
    assert!(stdout.contains("helper"));

    let gw_empty = MockGateway::start(|method, _| match method {
        "textDocument/prepareCallHierarchy" => serde_json::json!([{
            "name": "calculate",
            "kind": 12,
            "uri": "file:///src/lib.rs",
            "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 1, "character": 1 } },
            "selectionRange": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } }
        }]),
        "callHierarchy/outgoingCalls" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    })
    .await;

    let out_empty = run_cli(&ws, gw_empty.addr, &["callees", "src/lib.rs", "5", "8"]).await;
    assert!(out_empty.status.success());
    assert!(stdout_of(&out_empty).contains("no callees found."));
}

#[tokio::test]
async fn cli_lists_implementations_and_handles_none_found() {
    let ws = make_workspace();
    let path = ws.path("src/lib.rs");
    let p = path.clone();

    let gw = MockGateway::start(move |method, _| match method {
        "textDocument/implementation" => answers::locations(&p, &[(1, 1)]),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(&ws, gw.addr, &["impls", "src/lib.rs", "1", "1"]).await;
    assert!(out.status.success());
    assert!(stdout_of(&out).contains("Found 1 implementation(s):"));

    let gw_empty = MockGateway::start(|method, _| match method {
        "textDocument/implementation" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    })
    .await;

    let out_empty = run_cli(&ws, gw_empty.addr, &["impls", "src/lib.rs", "1", "1"]).await;
    assert!(out_empty.status.success());
    assert!(stdout_of(&out_empty).contains("No implementations found."));
}

#[tokio::test]
async fn cli_lists_document_symbols_with_kinds_and_line_numbers() {
    let ws = make_workspace();
    let gw = MockGateway::start(|method, _| match method {
        "textDocument/documentSymbol" => serde_json::json!([
            answers::document_symbol("Order", 23, 1, 3, 5),
            answers::document_symbol("calculate", 12, 5, 7, 8)
        ]),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(&ws, gw.addr, &["symbols", "src/lib.rs"]).await;
    assert!(out.status.success());
    let stdout = stdout_of(&out);
    assert!(stdout.contains("[Struct] Order (line 1)"));
    assert!(stdout.contains("[Function] calculate (line 5)"));
}

#[tokio::test]
async fn cli_checks_diagnostics_clean_and_with_errors_exiting_nonzero() {
    let ws = make_workspace();
    let gw_clean = MockGateway::start(|method, _| match method {
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    })
    .await;

    let out_clean = run_cli(&ws, gw_clean.addr, &["diagnostics", "src/lib.rs"]).await;
    assert!(out_clean.status.success());
    assert!(stdout_of(&out_clean).contains("0 error(s)"));

    let gw_err = MockGateway::start(|method, _| match method {
        "textDocument/diagnostic" => answers::error_at(1, 1, "E0001", "syntax error detected"),
        _ => serde_json::Value::Null,
    })
    .await;

    let out_err = run_cli(&ws, gw_err.addr, &["diagnostics", "src/lib.rs"]).await;
    assert_eq!(out_err.status.code(), Some(1));
    assert!(stdout_of(&out_err).contains("1 error(s)"));
    assert!(stdout_of(&out_err).contains("syntax error detected"));

    let out_json = run_cli(&ws, gw_clean.addr, &["diagnostics", "src/lib.rs", "--json"]).await;
    assert!(out_json.status.success());
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout_of(&out_json)).expect("parse diagnostics json");
    assert_eq!(parsed["errors"], 0);
}

#[tokio::test]
async fn cli_validates_proposed_content_from_file_and_stdin() {
    let ws = make_workspace();
    let proposed_path = ws.write("src/proposed.rs", "pub fn proposed() -> i32 { 10 }\n");

    let gw = MockGateway::start(|method, _| match method {
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    })
    .await;

    let out_file = run_cli(
        &ws,
        gw.addr,
        &[
            "validate",
            "src/lib.rs",
            "--from",
            proposed_path.to_str().unwrap(),
        ],
    )
    .await;
    assert!(out_file.status.success());
    assert!(stdout_of(&out_file).contains("0 error(s)"));

    let out_stdin = run_cli_with_stdin(
        &ws,
        gw.addr,
        &["validate", "src/lib.rs"],
        b"pub fn from_stdin() {}\n",
    )
    .await;
    assert!(out_stdin.status.success());
    assert!(stdout_of(&out_stdin).contains("0 error(s)"));

    let gw_err = MockGateway::start(|method, _| match method {
        "textDocument/diagnostic" => answers::error_at(1, 1, "E0999", "invalid replacement text"),
        _ => serde_json::Value::Null,
    })
    .await;

    let out_stdin_err = run_cli_with_stdin(
        &ws,
        gw_err.addr,
        &["validate", "src/lib.rs"],
        b"broken code\n",
    )
    .await;
    assert_eq!(out_stdin_err.status.code(), Some(1));
}

#[tokio::test]
async fn cli_scans_for_dead_code_reporting_unreferenced_items() {
    let ws = make_workspace();
    let gw = MockGateway::start(|method, _| match method {
        "textDocument/documentSymbol" => {
            serde_json::json!([answers::document_symbol("unused_item", 12, 1, 2, 8)])
        }
        "textDocument/references" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(&ws, gw.addr, &["dead-code"]).await;
    assert!(out.status.success());
    let stdout = stdout_of(&out);
    assert!(stdout.contains("dead code scan"));

    let out_json = run_cli(&ws, gw.addr, &["dead-code", "--json"]).await;
    assert!(out_json.status.success());
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout_of(&out_json)).expect("dead-code json parse");
    assert!(parsed.get("dead").is_some());
}

#[tokio::test]
async fn cli_scans_for_dead_code_with_reachability_flag() {
    let ws = make_workspace();
    let gw = MockGateway::start(|method, _| match method {
        "textDocument/documentSymbol" => {
            serde_json::json!([answers::document_symbol("unused_item", 12, 1, 2, 8)])
        }
        "textDocument/references" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(&ws, gw.addr, &["dead-code", "--reachability"]).await;
    assert!(out.status.success());
    let stdout = stdout_of(&out);
    assert!(stdout.contains("whole-program reachability scan"));

    let out_json = run_cli(&ws, gw.addr, &["dead-code", "--reachability", "--json"]).await;
    assert!(out_json.status.success());
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout_of(&out_json)).expect("dead-code json parse");
    assert!(parsed.get("reachability").is_some());
    assert!(parsed.get("dead").is_some());
}

#[tokio::test]
async fn cli_reads_remote_source_file_with_line_context() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "source",
            "/usr/lib/rust/lib.rs",
            "--line",
            "1",
            "--context",
            "5",
        ],
    )
    .await;
    assert!(out.status.success());
    assert!(stdout_of(&out).contains("mocked_remote_source"));
}

#[tokio::test]
async fn cli_reads_workspace_source_file_relative_and_absolute() {
    let ws = make_workspace();
    ws.write(
        "crates/prod-code-mcp/src/tools.rs",
        "// tools test\npub fn cli_source_marker() -> bool {\n    true\n}\n",
    );
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    // Documented relative path reproduction from issue #619:
    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "source",
            "crates/prod-code-mcp/src/tools.rs",
            "--line",
            "2",
            "--context",
            "1",
        ],
    )
    .await;
    assert!(out.status.success(), "stderr: {}", stderr_of(&out));
    let stdout = stdout_of(&out);
    assert!(stdout.contains("cli_source_marker"), "stdout: {stdout}");
    assert!(
        !stdout.contains("mocked_remote_source"),
        "should not be mocked remote source: {stdout}"
    );

    // Local absolute path:
    let abs = ws.path("crates/prod-code-mcp/src/tools.rs");
    let out_abs = run_cli(
        &ws,
        gw.addr,
        &[
            "source",
            &abs.to_string_lossy(),
            "--line",
            "2",
            "--context",
            "1",
        ],
    )
    .await;
    assert!(out_abs.status.success(), "stderr: {}", stderr_of(&out_abs));
    let stdout_abs = stdout_of(&out_abs);
    assert!(
        stdout_abs.contains("cli_source_marker"),
        "stdout: {stdout_abs}"
    );

    // Existing workspace file src/lib.rs:
    let out_lib = run_cli(
        &ws,
        gw.addr,
        &["source", "src/lib.rs", "--line", "5", "--context", "1"],
    )
    .await;
    assert!(out_lib.status.success(), "stderr: {}", stderr_of(&out_lib));
    let stdout_lib = stdout_of(&out_lib);
    assert!(stdout_lib.contains("calculate"), "stdout: {stdout_lib}");

    // Relative path outside workspace:
    let out_bad = run_cli(&ws, gw.addr, &["source", "../../etc/passwd"]).await;
    assert!(!out_bad.status.success());
    assert!(stderr_of(&out_bad).contains("outside the workspace"));
}

#[tokio::test]
async fn cli_lists_assists_and_applies_assist_with_edits() {
    let ws = make_workspace();
    let path = ws.path("src/lib.rs");
    let p = path.clone();

    let gw = MockGateway::start(move |method, _| match method {
        "prodCode/assists" => serde_json::json!([{
            "id": "inline_fn",
            "kind": "refactor.inline",
            "label": "Inline function",
            "subtype": 1
        }]),
        "prodCode/applyAssist" => answers::whole_file(
            &p,
            "pub struct Order {\n    pub order_id: String,\n}\n\npub fn calculate() -> i32 {\n    42\n}\n",
            "pub struct Order {\n    pub order_id: String,\n}\n\npub fn calculate() -> i32 {\n    100\n}\n",
        ),
        _ => serde_json::Value::Null,
    })
    .await;

    let out_list = run_cli(&ws, gw.addr, &["assists", "src/lib.rs", "5", "8"]).await;
    assert!(out_list.status.success());
    assert!(
        stdout_of(&out_list).contains("inline_fn --subtype 1  [refactor.inline]  Inline function")
    );

    let out_apply = run_cli(
        &ws,
        gw.addr,
        &[
            "assist",
            "src/lib.rs",
            "5",
            "8",
            "inline_fn",
            "--subtype",
            "1",
        ],
    )
    .await;
    assert!(out_apply.status.success());
    assert!(stdout_of(&out_apply).contains("applied `inline_fn`"));
}

#[tokio::test]
async fn cli_performs_safe_delete_updating_local_file() {
    let ws = make_workspace();
    let path = ws.path("src/lib.rs");
    let p = path.clone();

    let gw = MockGateway::start(move |method, _| match method {
        "prodCode/safeDelete" => answers::whole_file(
            &p,
            "pub struct Order {\n    pub order_id: String,\n}\n\npub fn calculate() -> i32 {\n    42\n}\n",
            "pub struct Order {\n    pub order_id: String,\n}\n",
        ),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(&ws, gw.addr, &["safe-delete", "src/lib.rs", "5", "8"]).await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    assert!(
        stdout_of(&out).contains("deleted; 1 path(s) updated"),
        "{}",
        stdout_of(&out)
    );
    assert!(!ws.read("src/lib.rs").contains("calculate"));
}

#[tokio::test]
async fn cli_renames_symbol_across_workspace_and_applies_edits() {
    let ws = make_workspace();
    let path = ws.path("src/lib.rs");
    let p = path.clone();

    let gw = MockGateway::start(move |method, _| match method {
        "textDocument/rename" => answers::whole_file(
            &p,
            "pub struct Order {\n    pub order_id: String,\n}\n\npub fn calculate() -> i32 {\n    42\n}\n",
            "pub struct Trade {\n    pub order_id: String,\n}\n\npub fn calculate() -> i32 {\n    42\n}\n",
        ),
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(&ws, gw.addr, &["rename", "src/lib.rs", "1", "12", "Trade"]).await;
    assert!(out.status.success());
    assert!(stdout_of(&out).contains("renamed to `Trade`"));
    assert!(ws.read("src/lib.rs").contains("pub struct Trade"));
}

#[tokio::test]
async fn cli_runs_remote_check_lint_and_test_with_exit_codes() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out_check = run_cli(&ws, gw.addr, &["check"]).await;
    assert!(out_check.status.success());

    let out_check_json = run_cli(&ws, gw.addr, &["check", "--json"]).await;
    assert!(out_check_json.status.success());

    let out_lint = run_cli(&ws, gw.addr, &["lint"]).await;
    assert!(out_lint.status.success());

    let out_test = run_cli(&ws, gw.addr, &["test", "calc_filter"]).await;
    assert!(out_test.status.success());

    gw.fail_exec.store(true, Ordering::Relaxed);

    let out_check_fail = run_cli(&ws, gw.addr, &["check"]).await;
    assert_eq!(out_check_fail.status.code(), Some(1));

    let out_lint_fail = run_cli(&ws, gw.addr, &["lint"]).await;
    assert_eq!(out_lint_fail.status.code(), Some(1));

    let out_test_fail = run_cli(&ws, gw.addr, &["test"]).await;
    assert_eq!(out_test_fail.status.code(), Some(1));
}

#[tokio::test]
async fn cli_test_sets_env_and_prints_events_then_the_report() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "test",
            "--env",
            "ECHO_A=1",
            "--env",
            "ECHO_B=x=y",
            "--events",
        ],
    )
    .await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let lines: Vec<serde_json::Value> = stdout_of(&out)
        .lines()
        .map(|l| serde_json::from_str(l).expect("every line is JSON"))
        .collect();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(
        lines[0],
        serde_json::json!({ "event": "test", "name": "ECHO_A=1", "ok": true })
    );
    assert_eq!(lines[1]["name"], "ECHO_B=x=y");
    assert_eq!(lines[2]["event"], "report");
    assert_eq!(lines[2]["report"]["usage"]["cpu_user_ms"], 1500);

    let text = run_cli(&ws, gw.addr, &["test"]).await;
    assert!(
        stdout_of(&text).contains("cpu 1.5s user 0.2s sys, peak 10 MB"),
        "{}",
        stdout_of(&text)
    );
    assert!(
        stdout_of(&text).contains(" on linux x86_64;"),
        "the platform is named: {}",
        stdout_of(&text)
    );

    let bad = run_cli(&ws, gw.addr, &["check", "--env", "NOEQUALS"]).await;
    assert_eq!(bad.status.code(), Some(1));
    assert!(
        stderr_of(&bad).contains("--env takes KEY=VALUE"),
        "{}",
        stderr_of(&bad)
    );
    let with_fix = run_cli(&ws, gw.addr, &["lint", "--fix", "--env", "A=1"]).await;
    assert_eq!(with_fix.status.code(), Some(2));
}

#[tokio::test]
async fn cli_executes_remote_commands_and_streams_output() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out = run_cli(
        &ws,
        gw.addr,
        &["exec", "--no-pull", "--", "cargo", "test", "-p", "fixture"],
    )
    .await;
    assert!(out.status.success());
    assert!(stdout_of(&out).contains("test result: ok"));

    gw.fail_exec.store(true, Ordering::Relaxed);
    let out_fail = run_cli(&ws, gw.addr, &["exec", "--", "cargo", "build"]).await;
    assert_eq!(out_fail.status.code(), Some(1));
    assert!(stderr_of(&out_fail).contains("error: failed to compile"));
}

#[tokio::test]
async fn cli_check_lint_test_benchmarks_accept_p_short_flag() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out_check = run_cli(&ws, gw.addr, &["check", "-p", "src"]).await;
    assert!(out_check.status.success(), "{}", stderr_of(&out_check));

    let out_lint = run_cli(&ws, gw.addr, &["lint", "-p", "src"]).await;
    assert!(out_lint.status.success(), "{}", stderr_of(&out_lint));

    let out_test = run_cli(&ws, gw.addr, &["test", "-p", "src"]).await;
    assert!(out_test.status.success(), "{}", stderr_of(&out_test));

    let out_bench = run_cli(&ws, gw.addr, &["benchmarks", "-p", "src"]).await;
    assert!(out_bench.status.success(), "{}", stderr_of(&out_bench));
}

#[tokio::test]
async fn cli_exec_accepts_env_flag_and_passes_to_remote() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "exec",
            "--env",
            "ECHO_CUSTOM=hello_world",
            "--",
            "cargo",
            "test",
        ],
    )
    .await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    assert!(stdout_of(&out).contains("test ECHO_CUSTOM=hello_world ... ok"));

    let bad = run_cli(
        &ws,
        gw.addr,
        &["exec", "--env", "NOEQUALS", "--", "cargo", "test"],
    )
    .await;
    assert_eq!(bad.status.code(), Some(125));
    assert!(
        stderr_of(&bad).contains("--env takes KEY=VALUE"),
        "{}",
        stderr_of(&bad)
    );
}

#[tokio::test]
async fn cli_nested_swift_exec_retains_discovered_macos_gateway_with_external_tokens() {
    let ws = make_workspace();
    let nested_swift = ws.root().join("nested_swift");
    std::fs::create_dir_all(&nested_swift).unwrap();
    std::fs::write(
        nested_swift.join("Package.swift"),
        "// swift-tools-version: 5.9\n",
    )
    .unwrap();
    std::fs::write(nested_swift.join("main.swift"), "print(\"hello swift\")\n").unwrap();

    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;
    *gw.reported_platform.lock().unwrap() = Some("macos aarch64".to_string());
    *gw.detected_engines.lock().unwrap() = Some(vec!["swift".to_string()]);
    let home = tempfile::tempdir().expect("home");
    let placement_dir = home.path().join(".local/share/prod_code");
    std::fs::create_dir_all(&placement_dir).unwrap();
    let ws_identity = prod_code_mcp::sync::workspace_identity(&ws.root());
    let ws_name = ws_identity.base.unwrap_or(ws_identity.name);
    let placement_content = serde_json::json!({
        "workspaces": {
            format!("{ws_name}#swift"): gw.addr.to_string(),
        }
    });
    std::fs::write(
        placement_dir.join("placement.json"),
        serde_json::to_vec_pretty(&placement_content).unwrap(),
    )
    .unwrap();

    let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args([
            "--remote",
            &gw.addr.to_string(),
            "exec",
            "--env",
            "PYTHONUNBUFFERED=1",
            "--env",
            "DEVELOPER_DIR=/Contents/Developer",
            "--",
            "echo",
            "hello_swift",
            "/Library/Developer",
        ])
        .env_remove("PROD_CODE_REMOTE")
        .env("HOME", home.path())
        .current_dir(&nested_swift)
        .output()
        .await
        .expect("run prod-code exec");

    assert!(
        out.status.success(),
        "exec must succeed using retained placement rather than falling back to localhost:\nstdout: {}\nstderr: {}",
        stdout_of(&out),
        stderr_of(&out)
    );
}

#[tokio::test]
async fn cli_exec_env_value_naming_nested_manifest_does_not_change_engine() {
    let ws = make_workspace();
    let nested_swift = ws.root().join("nested_swift");
    std::fs::create_dir_all(&nested_swift).unwrap();
    std::fs::write(
        nested_swift.join("Package.swift"),
        "// swift-tools-version: 5.9\n",
    )
    .unwrap();

    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;
    let home = tempfile::tempdir().expect("home");

    // From the Rust checkout root, pass --env CONFIG=nested_swift/Package.swift.
    // This must NOT treat the env value as a project hint, staying with the Rust engine.
    let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args([
            "--remote",
            &gw.addr.to_string(),
            "exec",
            "--env",
            "CONFIG=nested_swift/Package.swift",
            "--",
            "cargo",
            "test",
        ])
        .env("HOME", home.path())
        .current_dir(ws.root())
        .output()
        .await
        .expect("run prod-code exec");

    assert!(
        out.status.success(),
        "exec failed: stdout: {}, stderr: {}",
        stdout_of(&out),
        stderr_of(&out)
    );
}

#[tokio::test]
async fn cli_nested_swift_file_position_command_selects_nested_engine() {
    let ws = make_workspace();
    let nested_swift = ws.root().join("nested_swift");
    std::fs::create_dir_all(&nested_swift).unwrap();
    std::fs::write(
        nested_swift.join("Package.swift"),
        "// swift-tools-version: 5.9\n",
    )
    .unwrap();
    let main_swift = nested_swift.join("main.swift");
    std::fs::write(&main_swift, "func foo() {}\n").unwrap();

    let gw = MockGateway::start(|method, _| {
        if method == "callers" {
            serde_json::json!({
                "symbol": "foo",
                "callers": []
            })
        } else {
            serde_json::Value::Null
        }
    })
    .await;
    *gw.reported_platform.lock().unwrap() = Some("macos aarch64".to_string());
    *gw.detected_engines.lock().unwrap() = Some(vec!["swift".to_string()]);
    let home = tempfile::tempdir().expect("home");
    let placement_dir = home.path().join(".local/share/prod_code");
    std::fs::create_dir_all(&placement_dir).unwrap();
    let ws_identity = prod_code_mcp::sync::workspace_identity(&ws.root());
    let ws_name = ws_identity.base.unwrap_or(ws_identity.name);
    let placement_content = serde_json::json!({
        "workspaces": {
            format!("{ws_name}#swift"): gw.addr.to_string(),
        }
    });
    std::fs::write(
        placement_dir.join("placement.json"),
        serde_json::to_vec_pretty(&placement_content).unwrap(),
    )
    .unwrap();

    // From the Rust checkout root, run `callers nested_swift/main.swift 1 6`.
    // The positional file argument must be recognized as a project hint, routing to gw.addr (swift).
    let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args([
            "--remote",
            &gw.addr.to_string(),
            "callers",
            "nested_swift/main.swift",
            "1",
            "6",
        ])
        .env_remove("PROD_CODE_REMOTE")
        .env("HOME", home.path())
        .current_dir(ws.root())
        .output()
        .await
        .expect("run prod-code callers");

    assert!(
        out.status.success(),
        "callers on nested swift file must route via swift placement:\nstdout: {}\nstderr: {}",
        stdout_of(&out),
        stderr_of(&out)
    );
}

#[tokio::test]
async fn cli_nested_swift_migrate_type_with_path_selects_nested_engine() {
    let ws = make_workspace();
    let nested_swift = ws.root().join("nested_swift");
    std::fs::create_dir_all(&nested_swift).unwrap();
    std::fs::write(
        nested_swift.join("Package.swift"),
        "// swift-tools-version: 5.9\n",
    )
    .unwrap();
    let main_swift = nested_swift.join("main.swift");
    std::fs::write(&main_swift, "struct Foo {\n    var x: Int\n}\n").unwrap();

    let gw = MockGateway::start(|method, _| {
        if method == "textDocument/diagnostic" {
            answers::no_diagnostics()
        } else if method == "migrate_type" {
            serde_json::json!({
                "outcome": {
                    "rewritten_files": 0,
                    "applied": false
                },
                "declaration_rewritten": false,
                "diagnostics": []
            })
        } else {
            serde_json::Value::Null
        }
    })
    .await;
    *gw.reported_platform.lock().unwrap() = Some("macos aarch64".to_string());
    *gw.detected_engines.lock().unwrap() = Some(vec!["swift".to_string()]);
    let home = tempfile::tempdir().expect("home");
    let placement_dir = home.path().join(".local/share/prod_code");
    std::fs::create_dir_all(&placement_dir).unwrap();
    let ws_identity = prod_code_mcp::sync::workspace_identity(&ws.root());
    let ws_name = ws_identity.base.unwrap_or(ws_identity.name);
    let placement_content = serde_json::json!({
        "workspaces": {
            format!("{ws_name}#swift"): gw.addr.to_string(),
        }
    });
    std::fs::write(
        placement_dir.join("placement.json"),
        serde_json::to_vec_pretty(&placement_content).unwrap(),
    )
    .unwrap();

    // From the Rust checkout root, run `migrate-type Foo::x --to String --path nested_swift/main.swift --apply --force`.
    // The --path argument must be recognized as a project hint, routing to gw.addr (swift).
    let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args([
            "--remote",
            &gw.addr.to_string(),
            "migrate-type",
            "Foo::x",
            "--to",
            "String",
            "--path",
            "nested_swift/main.swift",
            "--apply",
            "--force",
        ])
        .env_remove("PROD_CODE_REMOTE")
        .env("HOME", home.path())
        .current_dir(ws.root())
        .output()
        .await
        .expect("run prod-code migrate-type");

    assert!(
        out.status.success(),
        "migrate-type with --path on nested swift file must route via swift placement:\nstdout: {}\nstderr: {}",
        stdout_of(&out),
        stderr_of(&out)
    );
    assert!(
        std::fs::read_to_string(&main_swift)
            .unwrap()
            .contains("var x: String")
    );
}

#[tokio::test]
async fn cli_diagnoses_test_suite_failures() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out = run_cli(&ws, gw.addr, &["diagnose"]).await;
    assert!(out.status.success());

    let out_json = run_cli(&ws, gw.addr, &["diagnose", "--json"]).await;
    assert!(out_json.status.success());
}

#[tokio::test]
async fn cli_diagnoses_assertion_failure_and_exposes_additive_fields_in_json() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;
    *gw.custom_exec.lock().unwrap() = Some(
        b"running 2 tests\ntest tests::it_panics ... FAILED\ntest tests::it_fails ... FAILED\n\nfailures:\n\n---- tests::it_panics stdout ----\n\nthread 'tests::it_panics' (4101) panicked at src/lib.rs:9:9:\nboom without values\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n\n---- tests::it_fails stdout ----\n\nthread 'tests::it_fails' (4102) panicked at src/lib.rs:13:9:\nassertion `left == right` failed\n  left: 4\n right: 5\n\nfailures:\n    tests::it_fails\n    tests::it_panics\n\ntest result: FAILED. 0 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n".to_vec(),
    );

    let out = run_cli(&ws, gw.addr, &["diagnose"]).await;
    assert_eq!(out.status.code(), Some(1));
    let stdout_text = stdout_of(&out);
    assert!(stdout_text.contains("assertion [assert_eq (left == right)]: left: 4, right: 5\n"));
    assert!(!stdout_text.contains("actual:"));

    let out_json = run_cli(&ws, gw.addr, &["diagnose", "--json"]).await;
    assert_eq!(out_json.status.code(), Some(1));
    let val: serde_json::Value = serde_json::from_slice(&out_json.stdout).expect("valid json");
    assert_eq!(val["tests_failed"], 2);
    let dossiers = val["dossiers"].as_array().expect("dossiers array");
    assert_eq!(dossiers.len(), 2);
    // The ordinary panic keeps its raw output and gets no other test's assertion.
    assert_eq!(dossiers[0]["test"], "tests::it_panics");
    assert!(
        dossiers[0]["output"]
            .as_str()
            .unwrap()
            .contains("boom without values")
    );
    assert!(dossiers[0].get("assertion").is_none());
    assert_eq!(dossiers[1]["test"], "tests::it_fails");
    let assertion = &dossiers[1]["assertion"];
    assert_eq!(assertion["format"], "assert_eq");
    assert_eq!(assertion["expression"], "left == right");
    assert_eq!(assertion["left"], "4");
    assert_eq!(assertion["right"], "5");
    // `assert_eq!` takes either order, so neither operand is called actual or expected.
    assert!(assertion.get("actual").is_none());
    assert!(assertion.get("expected").is_none());
    assert_eq!(assertion["operands"], serde_json::json!(["4", "5"]));
    assert_eq!(
        assertion["excerpt"],
        "assertion `left == right` failed\n  left: 4\n right: 5"
    );
}

#[tokio::test]
async fn cli_diagnose_keeps_blank_lines_inside_rust_debug_operands() {
    // Real cargo output of hand-written `Debug` values that print blank lines.
    let captured =
        include_str!("../../prod-code-mcp/tests/fixtures/assertions/cargo_test_blank_debug.txt");
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;
    *gw.custom_exec.lock().unwrap() = Some(captured.as_bytes().to_vec());

    let out = run_cli(&ws, gw.addr, &["diagnose"]).await;
    assert_eq!(out.status.code(), Some(1));
    let stdout_text = stdout_of(&out);
    assert!(stdout_text.contains(
        "assertion [assert_eq (left == right)]: left: Text(flat), right: Text(para one  para two)\n"
    ));
    assert!(!stdout_text.contains("actual:"));

    let out_json = run_cli(&ws, gw.addr, &["diagnose", "--json"]).await;
    assert_eq!(out_json.status.code(), Some(1));
    let val: serde_json::Value = serde_json::from_slice(&out_json.stdout).expect("valid json");
    let dossiers = val["dossiers"].as_array().expect("dossiers array");
    let dossier = |name: &str| {
        dossiers
            .iter()
            .find(|d| d["test"] == name)
            .unwrap_or_else(|| panic!("no dossier for {name}"))
    };
    let assertion = &dossier("tests::b_middle_blank_lines")["assertion"];
    assert_eq!(assertion["left"], "Doc {\n\n    three\n\n}");
    assert_eq!(assertion["right"], "Doc {\n\n    four\n\n}");
    assert!(assertion.get("actual").is_none());
    assert!(assertion.get("expected").is_none());
    let assertion = &dossier("tests::d_right_only_blank_lines")["assertion"];
    assert_eq!(assertion["left"], "Text(flat)");
    assert_eq!(assertion["right"], "Text(para one\n\npara two)");
    // A value ending in blank lines of its own is not shortened to fit libtest's separator.
    assert!(
        dossier("tests::e_trailing_blank_lines")
            .get("assertion")
            .is_none()
    );
}

#[tokio::test]
async fn cli_analyzes_git_diff_impact() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out = run_cli(&ws, gw.addr, &["impact"]).await;
    assert!(out.status.success());
    assert!(stdout_of(&out).contains("impact of HEAD"));

    let out_json = run_cli(&ws, gw.addr, &["impact", "--json"]).await;
    assert!(out_json.status.success());
}

#[tokio::test]
async fn cli_generates_fixture_for_named_type() {
    let ws = make_workspace();
    let path = ws.path("src/lib.rs");
    let p = path.clone();

    let gw = MockGateway::start(move |method, _| match method {
        "workspace/symbol" => serde_json::json!([answers::symbol("Order", 23, &p, 1, 1)]),
        "textDocument/documentSymbol" => {
            serde_json::json!([answers::document_symbol("Order", 23, 1, 3, 5)])
        }
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(&ws, gw.addr, &["fixture", "Order", "--no-verify"]).await;
    assert!(out.status.success());
    assert!(stdout_of(&out).contains("fixture for `Order`"));
}

#[tokio::test]
async fn cli_renames_schema_field_across_languages() {
    let ws = make_workspace();
    let gw = MockGateway::start(|method, _| match method {
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(
        &ws,
        gw.addr,
        &["schema-rename", "order_id", "--to", "trade_id"],
    )
    .await;
    assert!(out.status.success());
}

#[tokio::test]
async fn cli_changes_function_signature() {
    let ws = make_workspace();
    let path = ws.path("src/lib.rs");
    let p = path.clone();

    let gw = MockGateway::start(move |method, _| match method {
        "workspace/symbol" => serde_json::json!([answers::symbol("calculate", 12, &p, 5, 8)]),
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(
        &ws,
        gw.addr,
        &["change-signature", "calculate", "--param", "x: i32 = 0"],
    )
    .await;
    assert!(out.status.success());
}

#[tokio::test]
async fn cli_applies_structural_codemod_rule() {
    let ws = make_workspace();
    let gw = MockGateway::start(|method, _| match method {
        "prodCode/structuralReplace" => serde_json::Value::Null,
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "codemod",
            "$a.unwrap() ==>> $a.expect(\"invariant\")",
            "--path",
            "src/lib.rs",
        ],
    )
    .await;
    assert!(out.status.success());
    assert!(stdout_of(&out).contains("matches nothing"));
}

#[tokio::test]
async fn cli_searches_declarations_by_intent() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out = run_cli(&ws, gw.addr, &["search", "calculate order total"]).await;
    assert!(out.status.success());
    assert!(stdout_of(&out).contains("foo"));
}

#[tokio::test]
async fn cli_slices_symbol_dependencies() {
    let ws = make_workspace();
    let path = ws.path("src/lib.rs");
    let p = path.clone();

    let gw = MockGateway::start(move |method, _| match method {
        "workspace/symbol" => serde_json::json!([answers::symbol("calculate", 12, &p, 5, 8)]),
        "textDocument/documentSymbol" => {
            serde_json::json!([answers::document_symbol("calculate", 12, 5, 7, 8)])
        }
        "callHierarchy/outgoingCalls" => serde_json::json!([]),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(&ws, gw.addr, &["slice", "calculate"]).await;
    assert!(out.status.success());
    assert!(stdout_of(&out).contains("calculate"));

    let out_line = run_cli(&ws, gw.addr, &["slice", "src/lib.rs", "--line", "5"]).await;
    assert!(out_line.status.success());
}

#[tokio::test]
async fn cli_runs_shadow_hypotheses() {
    let ws = make_workspace();
    let spec_path = ws.write(
        "spec.json",
        r#"{"hypotheses":[{"name":"h1","edits":[{"path":"src/lib.rs","new_text":"pub fn b() {}\n"}]},{"name":"h2","edits":[{"path":"src/lib.rs","new_text":"pub fn c() {}\n"}]}]}"#,
    );
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "shadow-run",
            spec_path.to_str().unwrap(),
            "--",
            "cargo",
            "test",
        ],
    )
    .await;
    assert!(out.status.success());
    let text = stdout_of(&out);
    assert!(text.contains("h1") && text.contains("h2"), "{text}");
    assert!(!text.contains("hypo1"), "{text}");
}

/// #2067: `--tail-bytes` shows the start of a long failed output, which the fixed 4000-byte
/// tail cut off, and asks the node to keep at least that much.
#[tokio::test]
async fn cli_shadow_run_shows_as_much_failed_output_as_asked() {
    let ws = make_workspace();
    let spec_path = ws.write(
        "spec.json",
        r#"{"hypotheses":[{"name":"long","edits":[{"path":"src/lib.rs","new_text":"pub fn b() {}\n"}]}]}"#,
    );
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;
    let spec = spec_path.to_str().unwrap();

    let short = run_cli(&ws, gw.addr, &["shadow-run", spec, "--", "cargo", "test"]).await;
    assert!(!short.status.success());
    let text = stdout_of(&short);
    assert!(text.contains("end"), "{text}");
    assert!(!text.contains("SUMMARY-START"), "{text}");

    let long = run_cli(
        &ws,
        gw.addr,
        &[
            "shadow-run",
            spec,
            "--tail-bytes",
            "100000",
            "--",
            "cargo",
            "test",
        ],
    )
    .await;
    assert!(!long.status.success());
    let text = stdout_of(&long);
    assert!(text.contains("SUMMARY-START kept=100000"), "{text}");
}

#[tokio::test]
async fn cli_runs_pipelined_benchmark() {
    let ws = make_workspace();
    let gw = MockGateway::start(|method, _| match method {
        "textDocument/hover" => answers::hover("benchmark hover content"),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "bench",
            "--concurrency",
            "1",
            "--depth",
            "1",
            "--duration-secs",
            "1",
        ],
    )
    .await;
    assert!(out.status.success());
    assert!(stdout_of(&out).contains("Benchmark Results:"));
}

#[tokio::test]
async fn cli_and_benchmark_refuse_a_bad_selected_version_before_initialize() {
    let ws = make_workspace();
    let cli_gateway =
        MockGateway::start_with_protocol_version(2, |_, _| serde_json::Value::Null).await;
    let out = run_cli(&ws, cli_gateway.addr, &["hover", "src/lib.rs", "1", "1"]).await;
    assert!(!out.status.success());
    assert!(
        stderr_of(&out).contains("incompatible handshake response"),
        "{}",
        stderr_of(&out)
    );
    assert_eq!(cli_gateway.initializes.load(Ordering::Relaxed), 0);

    let bench_gateway =
        MockGateway::start_with_protocol_version(2, |_, _| serde_json::Value::Null).await;
    let out = run_cli(
        &ws,
        bench_gateway.addr,
        &[
            "bench",
            "--concurrency",
            "1",
            "--depth",
            "1",
            "--duration-secs",
            "1",
        ],
    )
    .await;
    assert!(out.status.success());
    assert!(stdout_of(&out).contains("Errors:              1"));
    assert_eq!(bench_gateway.initializes.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn cli_serves_mcp_protocol_over_stdio() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .arg("mcp")
        .arg("--remote")
        .arg(gw.addr.to_string())
        .env("HOME", ws.root())
        .current_dir(ws.root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn mcp");

    let init_line = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{},\"clientInfo\":{\"name\":\"test\",\"version\":\"0.1\"}}}\n";
    let list_line = "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\",\"params\":{}}\n";

    if let Some(mut stdin) = child.stdin.take() {
        use tokio::io::AsyncWriteExt;
        let _ = stdin.write_all(init_line.as_bytes()).await;
        let _ = stdin.write_all(list_line.as_bytes()).await;
        drop(stdin);
    }

    let output = child.wait_with_output().await.expect("wait mcp");
    assert!(output.status.success());
    let stdout = stdout_of(&output);
    assert!(stdout.contains("\"tools\""));
}

#[tokio::test]
async fn public_mcp_tool_refuses_a_bad_selected_version_before_initialize() {
    let ws = make_workspace();
    let gw = MockGateway::start_with_protocol_version(2, |_, _| serde_json::Value::Null).await;
    let input = concat!(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{},\"clientInfo\":{\"name\":\"test\",\"version\":\"0.1\"}}}\n",
        "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\",\"params\":{}}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"code_hover\",\"arguments\":{\"path\":\"src/lib.rs\",\"line\":1,\"character\":1}}}\n"
    );
    let output = run_cli_with_stdin(&ws, gw.addr, &["mcp"], input.as_bytes()).await;
    assert!(output.status.success(), "{}", stderr_of(&output));
    assert!(
        stdout_of(&output).contains("incompatible MCP handshake response"),
        "{}",
        stdout_of(&output)
    );
    assert_eq!(gw.initializes.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn cli_bridges_lsp_protocol_over_stdio() {
    let ws = make_workspace();
    let gw = MockGateway::start(|method, _| match method {
        "initialize" => serde_json::json!({ "capabilities": {} }),
        _ => serde_json::Value::Null,
    })
    .await;

    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .arg("lsp")
        .arg("--remote")
        .arg(gw.addr.to_string())
        .env("HOME", ws.root())
        .current_dir(ws.root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lsp");

    let init_payload =
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"capabilities\":{}}}";
    let msg = format!(
        "Content-Length: {}\r\n\r\n{}",
        init_payload.len(),
        init_payload
    );

    if let Some(mut stdin) = child.stdin.take() {
        use tokio::io::AsyncWriteExt;
        let _ = stdin.write_all(msg.as_bytes()).await;
        drop(stdin);
    }

    let output = child.wait_with_output().await.expect("wait lsp");
    assert!(output.status.success());
}

#[tokio::test]
async fn editor_bridge_refuses_a_bad_selected_version_before_initialize() {
    let ws = make_workspace();
    let gw = MockGateway::start_with_protocol_version(2, |_, _| serde_json::Value::Null).await;
    let init_payload =
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"capabilities\":{}}}";
    let input = format!(
        "Content-Length: {}\r\n\r\n{}",
        init_payload.len(),
        init_payload
    );
    let output = run_cli_with_stdin(&ws, gw.addr, &["lsp"], input.as_bytes()).await;
    assert!(output.status.success());
    assert!(
        stderr_of(&output).contains("incompatible editor handshake response"),
        "{}",
        stderr_of(&output)
    );
    assert!(
        stdout_of(&output).contains("incompatible editor handshake response"),
        "{}",
        stdout_of(&output)
    );
    assert_eq!(gw.initializes.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn cli_rejects_missing_required_arguments_with_clap_error() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out = run_cli(&ws, gw.addr, &["def"]).await;
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr_of(&out).contains("required"));
}

#[tokio::test]
async fn cli_rejects_invalid_numeric_positions() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out = run_cli(&ws, gw.addr, &["def", "src/lib.rs", "not_a_line", "5"]).await;
    assert_eq!(out.status.code(), Some(2));
}

#[tokio::test]
async fn cli_rejects_unknown_subcommands() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out = run_cli(&ws, gw.addr, &["bogus_subcommand"]).await;
    assert_eq!(out.status.code(), Some(2));
}

#[tokio::test]
async fn cli_rejects_invalid_assist_to_format() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out = run_cli(
        &ws,
        gw.addr,
        &["assists", "src/lib.rs", "1", "1", "--to", "invalid_range"],
    )
    .await;
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr_of(&out).contains("expected LINE:COL"));
}

#[tokio::test]
async fn cli_rejects_divergent_bench_with_too_few_workers() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out = run_cli(&ws, gw.addr, &["divergent-bench", "--workers", "3"]).await;
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr_of(&out).contains("at least 10 concurrent workers"));
}

/// The three refactorings that write whole files: each one reports a diff and, without
/// `--apply`, leaves the checkout alone.
#[tokio::test]
async fn cli_extracts_a_parameter_and_gives_every_caller_the_argument() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "pub fn render(text: &str) -> String {\n    let width = 80;\n    format!(\"{text}{width}\")\n}\n\npub fn caller() -> String {\n    render(\"x\")\n}\n",
        ),
    ]);
    let path = ws.path("src/lib.rs");
    let p = path.clone();

    let gw = MockGateway::start(move |method, _| match method {
        "textDocument/documentSymbol" => serde_json::json!([
            answers::document_symbol("render", 12, 1, 4, 8),
            answers::document_symbol("caller", 12, 6, 8, 8),
        ]),
        "textDocument/references" => answers::locations(&p, &[(7, 5)]),
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "extract-parameter",
            "src/lib.rs",
            "2",
            "17",
            "--to",
            "2:19",
            "--name",
            "width_limit",
            "--type",
            "usize",
        ],
    )
    .await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let text = stdout_of(&out);
    assert!(text.contains("width_limit: usize"), "{text}");
    assert!(text.contains("render(\"x\", 80)"), "{text}");
    assert!(text.contains("nothing was written"), "{text}");
    assert!(
        ws.read("src/lib.rs").contains("let width = 80;"),
        "the checkout is untouched without --apply"
    );

    // A malformed selection is rejected before anything is asked of the gateway.
    let bad = run_cli(
        &ws,
        gw.addr,
        &[
            "extract-parameter",
            "src/lib.rs",
            "2",
            "17",
            "--to",
            "nonsense",
            "--name",
            "x",
        ],
    )
    .await;
    assert!(!bad.status.success());
    assert!(stderr_of(&bad).contains("LINE:COL"), "{}", stderr_of(&bad));
}

#[tokio::test]
async fn cli_bundles_parameters_into_a_struct() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "pub fn build(name: &str, width: u32, height: u32) -> String {\n    let area = width * height;\n    format!(\"{name}{area}\")\n}\n\npub fn caller() -> String {\n    build(\"a\", 3, 4)\n}\n",
        ),
    ]);
    let path = ws.path("src/lib.rs");
    let p = path.clone();

    let gw = MockGateway::start(move |method, params| match method {
        "workspace/symbol" => serde_json::json!([answers::symbol("build", 12, &p, 1, 8)]),
        "textDocument/references" => {
            let ch = params
                .pointer("/position/character")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            match ch {
                7 => answers::locations(&p, &[(7, 5)]),
                25 => answers::locations(&p, &[(2, 16)]),
                37 => answers::locations(&p, &[(2, 24)]),
                _ => serde_json::json!([]),
            }
        }
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "parameter-object",
            "build",
            "--param",
            "width",
            "--param",
            "height",
            "--name",
            "Size",
        ],
    )
    .await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let text = stdout_of(&out);
    assert!(text.contains("pub struct Size"), "{text}");
    assert!(text.contains("Size { width: 3, height: 4 }"), "{text}");
    assert!(text.contains("nothing was written"), "{text}");
}

#[tokio::test]
async fn cli_moves_a_declaration_to_another_module() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("src/lib.rs", "pub mod home;\npub mod other;\n"),
        (
            "src/home.rs",
            "/// Says the name.\npub fn describe(p: &str) -> String {\n    p.to_string()\n}\n",
        ),
        ("src/other.rs", "//! The new home.\n"),
    ]);
    let home = ws.path("src/home.rs");
    let h = home.clone();

    let gw = MockGateway::start(move |method, _| match method {
        "workspace/symbol" => serde_json::json!([answers::symbol("describe", 12, &h, 2, 8)]),
        "textDocument/documentSymbol" => {
            serde_json::json!([answers::document_symbol("describe", 12, 2, 4, 8)])
        }
        "textDocument/references" => serde_json::json!([]),
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(&ws, gw.addr, &["move", "describe", "--to", "src/other.rs"]).await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let text = stdout_of(&out);
    assert!(text.contains("`describe` moved"), "{text}");
    assert!(
        text.contains("/// Says the name."),
        "the doc comment travels: {text}"
    );
    assert!(text.contains("nothing was written"), "{text}");
}

#[tokio::test]
async fn cli_migrates_a_declared_type_and_reports_what_no_longer_fits() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "pub struct Request {\n    pub timeout_secs: u64,\n}\n\npub fn use_it(r: &Request) -> u64 {\n    r.timeout_secs\n}\n",
        ),
    ]);

    // Each run pulls twice: the proposed text, where the mismatch is the migration's, then the
    // file on disk, which has no error.
    let pulls = std::sync::atomic::AtomicUsize::new(0);
    let gw = MockGateway::start(move |method, _| match method {
        "textDocument/references" => serde_json::json!([]),
        "textDocument/diagnostic"
            if pulls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                % 2 == 1 =>
        {
            serde_json::json!({ "kind": "full", "items": [] })
        }
        "textDocument/diagnostic" => serde_json::json!({ "kind": "full", "items": [
            { "severity": 1, "code": "E0308", "message": "expected u64, found Duration",
              "range": { "start": { "line": 5, "character": 4 }, "end": { "line": 5, "character": 18 } } }
        ] }),
        _ => serde_json::Value::Null,
    })
    .await;

    // A field is rarely in the workspace symbol index, so this is the position form.
    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "migrate-type",
            "src/lib.rs",
            "--line",
            "2",
            "--character",
            "9",
            "--to",
            "std::time::Duration",
            "--convert",
        ],
    )
    .await;
    // Sites that do not fit are reported as an error exit, because they are work to do.
    assert!(!out.status.success());
    let text = stdout_of(&out);
    assert!(text.contains("was: `u64`"), "{text}");
    assert!(text.contains("now: `std::time::Duration`"), "{text}");
    assert!(text.contains("1 site(s) in 1 file(s)"), "{text}");
    assert!(text.contains("r.timeout_secs"), "{text}");
    assert!(text.contains("they are the migration"), "{text}");
    // `--convert` tried `.into()` there; the analyzer still rejects the line, so it was taken back.
    assert!(text.contains("was tried here"), "{text}");
    assert!(
        ws.read("src/lib.rs").contains("pub timeout_secs: u64,"),
        "nothing is written without --apply"
    );
}

#[tokio::test]
async fn cli_encapsulates_a_field_and_rewrites_the_accesses_outside_its_file() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("src/lib.rs", "pub mod app;\npub mod config;\n"),
        (
            "src/config.rs",
            "pub struct Config {\n    pub name: String,\n}\n",
        ),
        (
            "src/app.rs",
            "use crate::config::Config;\n\npub fn shout(c: &Config) -> String {\n    c.name.to_uppercase()\n}\n",
        ),
    ]);
    let app = ws.path("src/app.rs");
    let gw = MockGateway::start(move |method, _| match method {
        "textDocument/references" => answers::locations(&app, &[(4, 7)]),
        "textDocument/diagnostic" => serde_json::json!({ "kind": "full", "items": [] }),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "encapsulate-field",
            "src/config.rs",
            "--line",
            "2",
            "--character",
            "9",
        ],
    )
    .await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let text = stdout_of(&out);
    assert!(
        text.contains("getter: `fn name(&self) -> &String`"),
        "{text}"
    );
    assert!(text.contains("+    c.name().to_uppercase()"), "{text}");
    assert!(
        text.contains("1 read(s) call a method on the field"),
        "a method call through a shared reference is flagged: {text}"
    );
    assert!(text.contains("nothing was written"), "{text}");
    assert!(ws.read("src/config.rs").contains("pub name: String"));
}

#[tokio::test]
async fn cli_encapsulate_field_resolves_class_name_without_path() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("src/user.ts", "export class User {\n    name: string;\n}\n"),
    ]);
    let user_file = ws.path("src/user.ts");
    let symbol_file = user_file.clone();
    let gw = MockGateway::start(move |method, _| match method {
        "workspace/symbol" => {
            serde_json::Value::Array(vec![answers::symbol("User", 5, &symbol_file, 1, 13)])
        }
        // The field's own symbol: encapsulation needs its analyzer identity (#1326).
        "textDocument/documentSymbol" => serde_json::json!([{
            "name": "User", "kind": 5,
            "selectionRange": {"start": {"line": 0, "character": 13}, "end": {"line": 0, "character": 17}},
            "children": [{
                "name": "name", "kind": 8,
                "selectionRange": {"start": {"line": 1, "character": 4}, "end": {"line": 1, "character": 8}}
            }]
        }]),
        "textDocument/diagnostic" => serde_json::json!({ "kind": "full", "items": [] }),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(
        &ws,
        gw.addr,
        &["encapsulate-field", "User", "--field", "name", "--apply"],
    )
    .await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    assert!(ws.read("src/user.ts").contains("private _name: string;"));
}

#[tokio::test]
async fn cli_extracts_a_field_and_initialises_it_where_the_struct_is_built() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "pub struct Store {\n    entries: Vec<u32>,\n}\n\nimpl Store {\n    pub fn new() -> Self {\n        Self { entries: Vec::new() }\n    }\n\n    pub fn limit(&self) -> usize {\n        let cap = 64 * 1024;\n        cap.min(self.entries.len())\n    }\n}\n",
        ),
    ]);
    let lib = ws.path("src/lib.rs");
    let def = lib.clone();
    let gw = MockGateway::start(move |method, _| match method {
        "textDocument/definition" => answers::locations(&def, &[(1, 12)]),
        "textDocument/references" => answers::locations(&lib, &[(5, 6), (7, 9)]),
        "textDocument/diagnostic" => serde_json::json!({ "kind": "full", "items": [] }),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "extract-field",
            "src/lib.rs",
            "11",
            "19",
            "--to",
            "11:28",
            "--name",
            "cap",
            "--type",
            "usize",
        ],
    )
    .await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let text = stdout_of(&out);
    assert!(text.contains("new field: `cap: usize`"), "{text}");
    assert!(
        text.contains("+        Self { cap: 64 * 1024, entries: Vec::new() }"),
        "{text}"
    );
    assert!(text.contains("+        let cap = self.cap;"), "{text}");
    assert!(text.contains("nothing was written"), "{text}");
    assert!(ws.read("src/lib.rs").contains("let cap = 64 * 1024;"));
}

/// `validate --compile` runs the project's check command on the proposed text, as
/// `compile: true` does for the MCP tools; it reports as text, so `--json` is refused (#376).
#[tokio::test]
async fn cli_validate_compile_runs_the_check_command_on_the_proposal() {
    let ws = make_workspace();
    let gw = MockGateway::start(|method, _| match method {
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::json!([]),
    })
    .await;
    let proposal = ws.root().join("proposal.rs");
    std::fs::write(&proposal, "pub fn calculate() -> i32 {\n    41\n}\n").unwrap();
    let proposal = proposal.to_string_lossy().into_owned();

    let out = run_cli(
        &ws,
        gw.addr,
        &["validate", "src/lib.rs", "--from", &proposal, "--compile"],
    )
    .await;
    assert!(
        stderr_of(&out).contains("Running the remote compiler check for the proposed changes..."),
        "{}",
        stderr_of(&out)
    );
    let text = stdout_of(&out);
    assert!(out.status.success(), "{text}{}", stderr_of(&out));
    // The compiler line is the full command record (#1322).
    assert!(
        text.contains(
            "argv=[\"cargo\",\"check\",\"--workspace\",\"--all-targets\",\"--message-format=json\"]"
        ) && text.contains("exit=0 error=null timed_out=false: 0 error(s)"),
        "{text}"
    );

    let json = run_cli(
        &ws,
        gw.addr,
        &[
            "validate",
            "src/lib.rs",
            "--from",
            &proposal,
            "--compile",
            "--json",
        ],
    )
    .await;
    assert!(!json.status.success());
    assert!(
        stderr_of(&json).contains("--compile reports as text"),
        "{}",
        stderr_of(&json)
    );
}

#[tokio::test]
async fn cli_validate_stream_validates_incrementally() {
    let ws = make_workspace();
    let gw = MockGateway::start(|method, _| match method {
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::json!([]),
    })
    .await;
    let proposal = ws.root().join("streamed_proposal.rs");
    std::fs::write(&proposal, "pub fn calculate() -> i32 {\n    42\n}\n").unwrap();
    let proposal = proposal.to_string_lossy().into_owned();

    let out = run_cli(
        &ws,
        gw.addr,
        &["validate", "src/lib.rs", "--from", &proposal, "--stream"],
    )
    .await;
    let text = stdout_of(&out);
    assert!(out.status.success(), "{text}{}", stderr_of(&out));
    assert!(
        text.contains("stream generation validated clean") || text.contains("Streamed validation"),
        "{text}"
    );
}

#[tokio::test]
async fn cli_validate_borrow_check_verifies_clean() {
    let ws = make_workspace();
    let gw = MockGateway::start(|method, _| match method {
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::json!([]),
    })
    .await;
    let proposal = ws.root().join("borrow_check_proposal.rs");
    std::fs::write(&proposal, "pub fn calculate() -> i32 {\n    42\n}\n").unwrap();
    let proposal = proposal.to_string_lossy().into_owned();

    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "validate",
            "src/lib.rs",
            "--from",
            &proposal,
            "--borrow-check",
        ],
    )
    .await;
    assert!(
        stderr_of(&out).contains("Running the remote compiler check for the proposed changes"),
        "{}",
        stderr_of(&out)
    );
}

#[tokio::test]
async fn cli_validate_chunk_and_session() {
    let ws = make_workspace();
    let gw = MockGateway::start(|method, _| match method {
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::json!([]),
    })
    .await;

    let out1 = run_cli(
        &ws,
        gw.addr,
        &[
            "validate",
            "src/lib.rs",
            "--chunk",
            "pub struct Client;\n",
            "--session",
            "cli-test-s1",
            "--reset",
        ],
    )
    .await;
    assert!(out1.status.success(), "{}", stderr_of(&out1));

    let out2 = run_cli(
        &ws,
        gw.addr,
        &[
            "validate",
            "src/lib.rs",
            "--chunk",
            "impl Client { pub fn run(&self) {} }\n",
            "--session",
            "cli-test-s1",
            "--close",
        ],
    )
    .await;
    let text = stdout_of(&out2);
    assert!(out2.status.success(), "{text}{}", stderr_of(&out2));
    assert!(text.contains("stream generation validated clean"), "{text}");
}

#[tokio::test]
async fn cli_validate_chunk_intercepts() {
    let ws = make_workspace();
    let gw = MockGateway::start(|method, _| match method {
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
        _ => serde_json::json!([]),
    })
    .await;

    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "validate",
            "src/lib.rs",
            "--chunk",
            "impl Client {\n    pub fn run(&self) {\n        self.hallucinated_execute();\n    }\n}\n",
            "--session",
            "cli-test-intercept",
            "--reset",
            "--close",
        ],
    )
    .await;
    assert!(!out.status.success(), "should fail on interception");
    let text = stdout_of(&out);
    assert!(text.contains("INTERCEPT"), "{text}");
    assert!(text.contains("hallucinated_execute"), "{text}");
}

/// `refs --symbol NAME --in DIR` answers for this checkout and the other one; `--in` needs a
/// name (#375).
#[tokio::test]
async fn cli_refs_in_another_checkout_answers_for_both() {
    let ws = make_workspace();
    let other = make_workspace();
    let (hits_p, hits_q) = (ws.path("src/lib.rs"), other.path("src/lib.rs"));
    let gw = MockGateway::start(move |method, params| {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
        match method {
            "workspace/symbol" => serde_json::json!([
                answers::symbol("calculate", 12, &hits_p, 5, 8),
                answers::symbol("calculate", 12, &hits_q, 5, 8)
            ]),
            "textDocument/references" if uri == answers::uri(&hits_q) => {
                answers::locations(&hits_q, &[(5, 8)])
            }
            "textDocument/references" => answers::locations(&hits_p, &[(5, 8), (6, 1)]),
            _ => serde_json::Value::Null,
        }
    })
    .await;

    let other_root = other.root().to_string_lossy().into_owned();
    let out = run_cli(
        &ws,
        gw.addr,
        &["refs", "--symbol", "calculate", "--in", &other_root],
    )
    .await;
    let text = stdout_of(&out);
    assert!(out.status.success(), "{text}{}", stderr_of(&out));
    assert!(text.contains("Found 2 reference(s)"), "{text}");
    assert!(text.contains("Found 1 reference(s)"), "{text}");
    assert!(
        text.ends_with("3 reference(s) in 2 checkout(s)\n"),
        "{text}"
    );

    let positional = run_cli(
        &ws,
        gw.addr,
        &["refs", "src/lib.rs", "5", "8", "--in", &other_root],
    )
    .await;
    assert!(!positional.status.success(), "--in needs --symbol");
}

/// The CLI finds a declaration by name, gives a file's outline under its own name, and takes a
/// name instead of a position — what the MCP tools already did (#93).
#[tokio::test]
async fn cli_finds_by_name_outlines_a_file_and_takes_a_symbol_for_a_position() {
    let ws = make_workspace();
    let path = ws.path("src/lib.rs");
    let p = path.clone();
    let gw = MockGateway::start(move |method, _| match method {
        "workspace/symbol" => serde_json::json!([answers::symbol("calculate", 12, &p, 5, 8)]),
        "textDocument/references" => answers::locations(&p, &[(5, 8)]),
        "textDocument/documentSymbol" => {
            serde_json::json!([answers::document_symbol("calculate", 12, 5, 7, 8)])
        }
        _ => serde_json::Value::Null,
    })
    .await;

    let found = run_cli(&ws, gw.addr, &["symbols", "calculate"]).await;
    assert!(found.status.success(), "{}", stderr_of(&found));
    let text = stdout_of(&found);
    assert!(
        text.contains("calculate") && text.contains("src/lib.rs:5:8"),
        "{text}"
    );

    let outline = run_cli(&ws, gw.addr, &["outline", "src/lib.rs"]).await;
    assert!(outline.status.success());
    assert!(stdout_of(&outline).contains("[Function] calculate (line 5)"));

    let refs = run_cli(&ws, gw.addr, &["refs", "--symbol", "calculate"]).await;
    assert!(refs.status.success(), "{}", stderr_of(&refs));
    assert!(
        stdout_of(&refs).contains("lib.rs:5"),
        "{}",
        stdout_of(&refs)
    );

    let neither = run_cli(&ws, gw.addr, &["refs"]).await;
    assert!(
        !neither.status.success(),
        "a position or a symbol is required"
    );
}

/// `--symbol NAME FILE` picks, among same-named symbols, the one in FILE, as `path` does for
/// the MCP tools (#330); clap used to refuse FILE next to `--symbol`.
#[tokio::test]
async fn cli_takes_a_file_to_tell_same_named_symbols_apart() {
    let ws = make_workspace();
    ws.write("src/other.rs", "pub fn calculate() -> i32 {\n    7\n}\n");
    let lib = ws.path("src/lib.rs");
    let other = ws.path("src/other.rs");
    let (l, o) = (lib.clone(), other.clone());
    let gw = MockGateway::start(move |method, params| match method {
        "workspace/symbol" => serde_json::json!([
            answers::symbol("calculate", 12, &l, 5, 8),
            answers::symbol("calculate", 12, &o, 1, 8)
        ]),
        "textDocument/references" => {
            let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
            if uri.ends_with("other.rs") {
                answers::locations(&o, &[(1, 8)])
            } else {
                answers::locations(&l, &[(5, 8)])
            }
        }
        _ => serde_json::Value::Null,
    })
    .await;

    let both = run_cli(&ws, gw.addr, &["refs", "--symbol", "calculate"]).await;
    let both_stdout = stdout_of(&both);
    assert!(
        both.status.success()
            && both_stdout.contains("=== [1/2]")
            && both_stdout.contains("=== [2/2]"),
        "two candidates without a file should return both (#1120): {both_stdout}{}",
        stderr_of(&both)
    );
    let picked = run_cli(
        &ws,
        gw.addr,
        &["refs", "--symbol", "calculate", "src/other.rs"],
    )
    .await;
    assert!(picked.status.success(), "{}", stderr_of(&picked));
    let text = stdout_of(&picked);
    assert!(text.contains("other.rs:1"), "{text}");
    assert!(!text.contains("lib.rs:5"), "{text}");
}

/// The command line's outline of a file no language server serves says so and exits non-zero,
/// where it printed the server's `null` (#362).
#[tokio::test]
async fn cli_outline_of_a_file_no_server_serves_is_an_error() {
    let ws = make_workspace();
    ws.write("scripts/build.zig", "pub fn main() void {}\n");
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out = run_cli(&ws, gw.addr, &["outline", "scripts/build.zig"]).await;
    assert!(!out.status.success(), "{}", stdout_of(&out));
    let stderr = stderr_of(&out);
    // Since #1067 the node is refused before the query: it lists no zig server.
    assert!(
        stderr.contains("no reachable gateway serves zig")
            && stderr.contains("add a node with the zig language server installed"),
        "{stderr}"
    );
    assert!(!stdout_of(&out).contains("null"), "{}", stdout_of(&out));
}

/// A shell script's outline is read from the file, so a cluster with no shell language server
/// still answers it (#1851).
#[tokio::test]
async fn cli_outline_of_a_shell_script_needs_no_shell_server() {
    let ws = make_workspace();
    ws.write(
        "scripts/build.sh",
        "#!/bin/sh\nbuild() {\n  echo hi\n}\nfunction deploy {\n  :\n}\n",
    );
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;

    let out = run_cli(&ws, gw.addr, &["outline", "scripts/build.sh"]).await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let text = stdout_of(&out);
    assert!(text.contains("[Function] build (line 2)"), "{text}");
    assert!(text.contains("[Function] deploy (line 5)"), "{text}");
}

/// `exec` does not carry standard input to the node; a heredoc given to it is refused before
/// anything runs, not dropped while the command reports success (#1944).
#[tokio::test]
async fn cli_exec_refuses_standard_input_it_would_drop() {
    use tokio::io::AsyncWriteExt;
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;
    let remote = gw.addr.to_string();

    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args(["--remote", &remote, "exec", "--", "python3", "-"])
        .env("PROD_CODE_REMOTE", &remote)
        .env("HOME", ws.root())
        .current_dir(ws.root())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("run prod-code");
    let mut stdin = child.stdin.take().expect("stdin");
    stdin
        .write_all(b"print('stdin-marker')\n")
        .await
        .expect("write the program");
    let out = child.wait_with_output().await.expect("wait for prod-code");
    drop(stdin);

    assert!(!out.status.success(), "{}", stdout_of(&out));
    let stderr = stderr_of(&out);
    assert!(
        stderr.contains("exec does not forward standard input") && stderr.contains("python3 -c"),
        "{stderr}"
    );
}

/// The command line takes the outline's filters and budget (#368).
#[tokio::test]
async fn cli_outline_takes_kinds_and_a_budget() {
    let ws = make_workspace();
    ws.write("src/other.rs", "pub fn other() {}\n");
    let gw = MockGateway::start(|method, _| match method {
        "textDocument/documentSymbol" => serde_json::json!([
            answers::document_symbol("calculate", 12, 5, 7, 8),
            answers::document_symbol("Holder", 23, 9, 9, 12),
        ]),
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(
        &ws,
        gw.addr,
        &["outline", "src", "--kinds", "function", "--max-bytes", "60"],
    )
    .await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let stdout = stdout_of(&out);
    assert!(stdout.contains("[Function] calculate (line 5)"), "{stdout}");
    assert!(!stdout.contains("Holder"), "{stdout}");
    assert!(
        stdout.contains("The listing stops at the budget of 60 bytes"),
        "{stdout}"
    );
}

#[tokio::test]
async fn cli_outlines_a_directory_and_exits_zero() {
    let ws = make_workspace();
    ws.write("src/other.rs", "pub fn other() {}\n");
    ws.write("src/README.md", "# Module docs\n");
    let gw = MockGateway::start(|method, params| match method {
        "textDocument/documentSymbol" => {
            let uri = params
                .get("textDocument")
                .and_then(|t| t.get("uri"))
                .and_then(|u| u.as_str())
                .unwrap_or("");
            if uri.ends_with("lib.rs") || uri.ends_with("other.rs") {
                serde_json::json!([answers::document_symbol("calculate", 12, 5, 7, 8)])
            } else {
                serde_json::Value::Null
            }
        }
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(&ws, gw.addr, &["outline", "src"]).await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let stdout = stdout_of(&out);
    assert!(stdout.contains("Outline for src/lib.rs:"), "{stdout}");
    assert!(stdout.contains("Outline for src/other.rs:"), "{stdout}");
    assert!(stdout.contains("[Function] calculate (line 5)"), "{stdout}");
    assert!(stdout.contains("2 file(s) outlined, 1 skipped"), "{stdout}");
}

#[tokio::test]
async fn cli_validates_several_files_together() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("src/lib.rs", "pub mod other;\npub use other::VALUE;\n"),
        ("src/other.rs", "pub const VALUE: u32 = 1;\n"),
        (
            "proposed_lib.rs",
            "pub mod other;\npub use other::{VALUE, MORE};\n",
        ),
        (
            "proposed_other.rs",
            "pub const VALUE: u32 = 1;\npub const MORE: u32 = 2;\n",
        ),
    ]);
    let gw = MockGateway::start(|method, _| match method {
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    })
    .await;
    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "validate",
            "src/lib.rs",
            "--from",
            "proposed_lib.rs",
            "--with",
            "src/other.rs=proposed_other.rs",
        ],
    )
    .await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let text = stdout_of(&out);
    assert!(text.contains("src/lib.rs: 0 error(s)"), "{text}");
    assert!(text.contains("src/other.rs: 0 error(s)"), "{text}");
    assert!(stderr_of(&out).contains("2 file(s) analysed together"));

    let bad = run_cli(
        &ws,
        gw.addr,
        &[
            "validate",
            "src/lib.rs",
            "--from",
            "proposed_lib.rs",
            "--with",
            "no-equals-sign",
        ],
    )
    .await;
    assert!(!bad.status.success());
    assert!(
        stderr_of(&bad).contains("--with takes FILE=NEW"),
        "{}",
        stderr_of(&bad)
    );
}

#[tokio::test]
async fn every_subcommand_has_its_own_help_line() {
    let ws = make_workspace();
    let out = run_cli(&ws, "127.0.0.1:1".parse().unwrap(), &["--help"]).await;
    let text = stdout_of(&out);
    let line_of = |name: &str| {
        let lines: Vec<&str> = text.lines().collect();
        for (i, l) in lines.iter().enumerate() {
            let trimmed = l.trim_start();
            if trimmed.starts_with(&format!("{name} ")) {
                return trimmed.to_string();
            }
            if trimmed == name {
                return lines
                    .get(i + 1)
                    .map(|next| format!("{trimmed} {}", next.trim_start()))
                    .unwrap_or_default();
            }
        }
        String::new()
    };
    assert!(
        line_of("change-signature").contains("Change what a function takes"),
        "{text}"
    );
    assert!(
        !line_of("migrate-type").contains("what a function takes"),
        "{text}"
    );
    assert!(
        line_of("outline").contains("declarations of a file"),
        "{text}"
    );
}

#[tokio::test]
async fn cli_wraps_a_return_type_and_names_the_caller_that_cannot_propagate() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "pub fn plain() -> u32 {\n    5\n}\n\npub fn caller() -> u32 {\n    plain()\n}\n",
        ),
    ]);
    let lib = ws.path("src/lib.rs");
    let (l1, l2) = (lib.clone(), lib.clone());
    let gw = MockGateway::start(move |method, _| match method {
        "prodCode/applyAssist" => answers::whole_file(
            &l1,
            "pub fn plain() -> u32 {\n    5\n}\n\npub fn caller() -> u32 {\n    plain()\n}\n",
            "pub fn plain() -> Option<u32> {\n    Some(5)\n}\n\npub fn caller() -> u32 {\n    plain()\n}\n",
        ),
        "textDocument/references" => answers::locations(&l2, &[(6, 5)]),
        "textDocument/diagnostic" => serde_json::json!({ "kind": "full", "items": [] }),
        _ => serde_json::Value::Null,
    })
    .await;
    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "wrap-return",
            "src/lib.rs",
            "--line",
            "1",
            "--character",
            "8",
            "--wrapper",
            "option",
        ],
    )
    .await;
    assert!(!out.status.success(), "a blocked caller is an error exit");
    let text = stdout_of(&out);
    assert!(text.contains("now returns: `Option<u32>`"), "{text}");
    assert!(text.contains("the caller returns `u32`"), "{text}");
    assert!(
        ws.read("src/lib.rs").contains("-> u32 {\n    5"),
        "nothing written"
    );
}

#[tokio::test]
async fn cli_makes_a_method_static_and_rewrites_its_call() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "pub struct S;\n\nimpl S {\n    pub fn one(&self) -> u32 {\n        1\n    }\n}\n\npub fn f(s: &S) -> u32 {\n    s.one()\n}\n",
        ),
    ]);
    let lib = ws.path("src/lib.rs");
    let gw = MockGateway::start(move |method, _| match method {
        "textDocument/references" => answers::locations(&lib, &[(10, 7)]),
        "textDocument/diagnostic" => serde_json::json!({ "kind": "full", "items": [] }),
        _ => serde_json::Value::Null,
    })
    .await;
    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "make-static",
            "src/lib.rs",
            "--line",
            "4",
            "--character",
            "12",
        ],
    )
    .await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let text = stdout_of(&out);
    assert!(text.contains("+    pub fn one() -> u32 {"), "{text}");
    assert!(text.contains("+    S::one()"), "{text}");
    assert!(text.contains("nothing was written"), "{text}");
}

#[tokio::test]
async fn cli_converts_a_function_to_a_method_and_rewrites_its_call() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "pub struct S;\n\nimpl S {\n    pub fn one(s: &S) -> u32 {\n        let _ = s;\n        1\n    }\n}\n\npub fn f(s: &S) -> u32 {\n    S::one(s)\n}\n",
        ),
    ]);
    let lib = ws.path("src/lib.rs");
    let gw = MockGateway::start(move |method, params| {
        let character = params
            .pointer("/position/character")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        match method {
            // The parameter `s` (4:16), then the function `one` (4:12).
            "textDocument/references" if character == 15 => answers::locations(&lib, &[(5, 17)]),
            "textDocument/references" => answers::locations(&lib, &[(11, 8)]),
            "textDocument/diagnostic" => serde_json::json!({ "kind": "full", "items": [] }),
            _ => serde_json::Value::Null,
        }
    })
    .await;
    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "convert-to-method",
            "src/lib.rs",
            "--line",
            "4",
            "--character",
            "12",
        ],
    )
    .await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let text = stdout_of(&out);
    assert!(text.contains("+    pub fn one(&self) -> u32 {"), "{text}");
    assert!(text.contains("+        let _ = self;"), "{text}");
    // `S::one(s)` stays valid for a `&self` method and keeps receiver coercion and dispatch,
    // so the qualified call is left as it is.
    assert!(
        text.contains(
            "src/lib.rs:11:8 (qualified call retained to preserve receiver coercion and dispatch)"
        ),
        "{text}"
    );
    assert!(!text.contains("+    s.one()"), "{text}");
    assert!(text.contains("nothing was written"), "{text}");
}

#[tokio::test]
async fn cli_inverts_a_predicate_and_its_call() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "pub fn is_on(x: u8) -> bool {\n    x > 0\n}\n\npub fn f(x: u8) -> bool {\n    is_on(x)\n}\n",
        ),
    ]);
    let lib = ws.path("src/lib.rs");
    let gw = MockGateway::start(move |method, _| match method {
        "textDocument/references" => answers::locations(&lib, &[(6, 5)]),
        "textDocument/diagnostic" => serde_json::json!({ "kind": "full", "items": [] }),
        _ => serde_json::Value::Null,
    })
    .await;
    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "invert-boolean",
            "src/lib.rs",
            "--line",
            "1",
            "--character",
            "8",
            "--to",
            "is_off",
        ],
    )
    .await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let text = stdout_of(&out);
    assert!(text.contains("+    !(x > 0)"), "{text}");
    assert!(text.contains("+    !is_off(x)"), "{text}");
}

#[tokio::test]
async fn cli_makes_a_parameter_generic() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "pub fn show(x: &u32) -> String {\n    x.to_string()\n}\n",
        ),
    ]);
    let gw = MockGateway::start(move |method, _| match method {
        "textDocument/references" => serde_json::json!([]),
        "textDocument/diagnostic" => serde_json::json!({ "kind": "full", "items": [] }),
        _ => serde_json::Value::Null,
    })
    .await;
    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "generify",
            "src/lib.rs",
            "--line",
            "1",
            "--character",
            "8",
            "--param",
            "x",
            "--bound",
            "std::fmt::Display",
            "--as",
            "D",
        ],
    )
    .await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let text = stdout_of(&out);
    assert!(
        text.contains("now: `fn show<D: std::fmt::Display>(x: &D)`"),
        "{text}"
    );
    assert!(text.contains("nothing was written"), "{text}");
}

/// The refactoring subcommands added with roadmap 7.1.2, 7.1.5, 7.2 and 8.6 parse their
/// arguments and reach their tool: a clap error exits 2, anything the tool answers does not.
#[tokio::test]
async fn cli_new_refactoring_subcommands_parse_and_reach_their_tools() {
    let ws = make_workspace();
    let gw = MockGateway::start(|method, _| match method {
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => serde_json::Value::Null,
    })
    .await;
    for args in [
        &[
            "extract-delegate",
            "src/lib.rs",
            "1",
            "5",
            "--fields",
            "order_id",
            "--name",
            "Id",
            "--field",
            "id",
        ][..],
        &[
            "extract-trait",
            "src/lib.rs",
            "1",
            "5",
            "--methods",
            "a,b",
            "--name",
            "T",
        ][..],
        &[
            "introduce-variable",
            "src/lib.rs",
            "6",
            "5",
            "--to",
            "6:7",
            "--name",
            "v",
        ][..],
        &["loop-to-iterator", "src/lib.rs", "5", "1"][..],
        &["prune", "--max-files", "5"][..],
        &["move-method", "src/lib.rs", "1", "8", "--to-param", "x"][..],
        &["validate", "--diff", "no-such.patch"][..],
        &["impact", "--ci", "--depth", "1"][..],
        &["move-method", "src/lib.rs", "1", "8", "--to-type", "X"][..],
        &["callers", "src/lib.rs", "5", "8", "--depth", "3"][..],
        &["supertypes", "src/lib.rs", "1", "12"][..],
        &["supertypes", "--symbol", "Cache"][..],
        &["callees", "--symbol", "calculate", "--depth", "2"][..],
        &[
            "schema-rename",
            "order_id",
            "--to",
            "trade_id",
            "--repo",
            ".",
        ][..],
        &[
            "move-module",
            "src/lib.rs",
            "--to",
            "src/x/lib.rs",
            "--verify",
            "compile",
        ][..],
        &[
            "extract-function",
            "src/lib.rs",
            "6",
            "5",
            "--to",
            "6:7",
            "--name",
            "f",
            "--no-duplicates",
            "--verify",
            "compile",
        ][..],
        &[
            "extract-function",
            "src/lib.rs",
            "6",
            "5",
            "--to",
            "6:7",
            "--name",
            "g",
            "--parameterize",
            "--other-files",
        ][..],
    ] {
        let out = run_cli(&ws, gw.addr, args).await;
        assert_ne!(out.status.code(), Some(2), "{args:?}: {}", stderr_of(&out));
        assert!(!stderr_of(&out).contains("unexpected argument"), "{args:?}");
    }
    // A malformed `--to` is the CLI's own error, not the tool's.
    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "introduce-variable",
            "src/lib.rs",
            "6",
            "5",
            "--to",
            "six",
            "--name",
            "v",
        ],
    )
    .await;
    assert!(!out.status.success());
    assert!(
        stderr_of(&out).contains("--to takes LINE:COL"),
        "{}",
        stderr_of(&out)
    );
}

/// `prod-code lsp` in a project the node has never seen: the checkout is pushed before the
/// handshake, under the name the handshake then uses, and a file written while the editor runs
/// reaches the node on a connection of its own (#316). Before, the bridge pushed nothing, and
/// the node detected no language in an empty copy and answered every request with nothing.
#[tokio::test]
async fn lsp_pushes_the_checkout_before_its_handshake_and_every_change_after_it() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let ws = make_workspace();
    // The sync keeps its watermark under HOME: outside the checkout, or the watcher sees it.
    let home = tempfile::tempdir().expect("home");
    let (addr, seen) = recording_gateway(|_| None, HashMap::new()).await;

    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .arg("lsp")
        .arg("--remote")
        .arg(addr.to_string())
        .env("HOME", home.path())
        .current_dir(ws.root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn lsp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().expect("stdout"));
    let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}"#;
    // Header names are case-insensitive, and some editors send them in lower case.
    stdin
        .write_all(format!("content-length: {}\r\n\r\n{init}", init.len()).as_bytes())
        .await
        .expect("write initialize");
    let mut header = String::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(30),
        stdout.read_line(&mut header),
    )
    .await
    .expect("initialize is answered")
    .expect("read the answer");
    assert!(header.starts_with("Content-Length:"), "{header}");

    ws.write("src/added.rs", "pub fn added() {}\n");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let pushed = |seen: &[(usize, String)]| {
        seen.iter().any(|(connection, event)| {
            *connection > 1 && event.starts_with("sync ") && event.contains("src/added.rs")
        })
    };
    while std::time::Instant::now() < deadline && !pushed(&seen.lock().expect("log")) {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    drop(stdin);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), child.wait()).await;

    let seen = seen.lock().expect("log").clone();
    let first: Vec<&String> = seen
        .iter()
        .filter(|(connection, _)| *connection == 1)
        .map(|(_, event)| event)
        .collect();
    let probe = first.iter().position(|e| e.starts_with("probe "));
    let handshake = first.iter().position(|e| e.starts_with("handshake "));
    assert!(
        matches!((probe, handshake), (Some(p), Some(h)) if p < h),
        "the checkout is pushed before the handshake: {seen:?}"
    );
    let name = |event: &str| event.split(' ').nth(1).map(str::to_string);
    assert_eq!(
        name(first[probe.unwrap()]),
        name(first[handshake.unwrap()]),
        "the handshake names the workspace the sync filled: {seen:?}"
    );
    assert!(
        first[handshake.unwrap()].ends_with("purpose=editor"),
        "the session says it is an editor's, so diagnostics are pushed to it: {seen:?}"
    );
    assert!(
        first.iter().any(|e| *e == "lsp initialize"),
        "the editor's messages go to the session: {seen:?}"
    );
    assert!(
        pushed(&seen),
        "a file written while the editor runs is pushed: {seen:?}"
    );
}

/// What a recording gateway saw, in order of arrival: the connection and the event.
type Seen = Arc<std::sync::Mutex<Vec<(usize, String)>>>;

/// A gateway that answers the sync, the handshake, `initialize`, the LSP requests `answer` has a
/// result for, and reads of the node's `files`, and records every message with its connection.
async fn recording_gateway<F>(answer: F, files: HashMap<String, String>) -> (SocketAddr, Seen)
where
    F: Fn(&serde_json::Value) -> Option<serde_json::Value> + Send + Sync + 'static,
{
    recording_gateway_with(answer, files, true).await
}

/// [`recording_gateway`]; with `later_connections` false it closes every connection after the
/// first as soon as it is accepted, so the editor's session stands and every push after it fails.
async fn recording_gateway_with<F>(
    answer: F,
    files: HashMap<String, String>,
    later_connections: bool,
) -> (SocketAddr, Seen)
where
    F: Fn(&serde_json::Value) -> Option<serde_json::Value> + Send + Sync + 'static,
{
    let answer = Arc::new(answer);
    let seen: Seen = Arc::default();
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let log = Arc::clone(&seen);
    tokio::spawn(async move {
        let mut connections = 0;
        while let Ok((socket, _)) = listener.accept().await {
            let mut framed = Framed::new(socket, ProdCodeCodec::new());
            // The engine check of a single named node (#1067) is its own status connection:
            // it is answered and not counted, so the script's connections stay the session's.
            let first = match framed.next().await {
                Some(Ok(WireMessage::ClusterRequest)) => {
                    let _ = framed
                        .send(WireMessage::ClusterResponse(ClusterResponse {
                            this_node: addr.to_string(),
                            nodes: Vec::new(),
                        }))
                        .await;
                    continue;
                }
                Some(Ok(WireMessage::StatusRequest)) => {
                    let _ = framed
                        .send(WireMessage::StatusResponse(StatusResponse {
                            detected_engines: vec!["rust".to_string(), "go".to_string()],
                            ..Default::default()
                        }))
                        .await;
                    continue;
                }
                Some(Ok(msg)) => msg,
                _ => continue,
            };
            connections += 1;
            if !later_connections && connections > 1 {
                drop(framed);
                continue;
            }
            let (log, connection) = (Arc::clone(&log), connections);
            let (answer, files) = (Arc::clone(&answer), files.clone());
            tokio::spawn(async move {
                let mut pending = Some(first);
                loop {
                    let msg = match pending.take() {
                        Some(msg) => msg,
                        None => match framed.next().await {
                            Some(Ok(msg)) => msg,
                            _ => break,
                        },
                    };
                    let (event, reply) = match msg {
                        WireMessage::SyncProbeRequest(req) => (
                            format!("probe {}", req.base_workspace_name.unwrap_or_default()),
                            Some(WireMessage::SyncProbeResponse(SyncProbeResponse {
                                server_workspace_root: req.client_workspace_root,
                                seeded: false,
                                files_deleted: 0,
                                missing: Vec::new(),
                            })),
                        ),
                        WireMessage::SyncRequest(req) => (
                            format!(
                                "sync {}",
                                req.files
                                    .iter()
                                    .map(|f| f.relative_path.as_str())
                                    .collect::<Vec<_>>()
                                    .join(",")
                            ),
                            Some(WireMessage::SyncResponse(SyncResponse {
                                server_workspace_root: req.client_workspace_root,
                                files_updated: req.files.len(),
                                files_deleted: 0,
                                bytes_transferred: 0,
                                duration_ms: 1,
                                workspace_was_fresh: false,
                                stale_paths: Vec::new(),
                            })),
                        ),
                        WireMessage::HandshakeRequest(req) => (
                            format!(
                                "handshake {} engine={} purpose={}",
                                req.base_workspace_name.unwrap_or_default(),
                                req.preferred_engine.unwrap_or_default(),
                                req.purpose.unwrap_or_default()
                            ),
                            Some(WireMessage::HandshakeResponse(HandshakeResponse {
                                protocol_version: PROTOCOL_VERSION,
                                server_pid: std::process::id(),
                                session_id: 1,
                                server_workspace_root: req.client_workspace_root,
                                detected_engine: "rust".to_string(),
                                stale_paths: Vec::new(),
                                engine_age_ms: None,
                                index_gated: false,
                                capabilities: None,
                            })),
                        ),
                        WireMessage::ExecRequest(req) => {
                            let _ = framed
                                .send(WireMessage::ExecChunk(ExecChunk {
                                    stderr: false,
                                    data: Some(b"test result: ok. 0 passed; 0 failed\n".to_vec()),
                                }))
                                .await;
                            (
                                format!("exec {}", req.command.join(" ")),
                                Some(WireMessage::ExecExit(ExecExit {
                                    exit_code: Some(0),
                                    duration_ms: 1,
                                    server_workspace_root: req.client_workspace_root,
                                    timed_out: false,
                                    error: None,
                                    usage: None,
                                    platform: None,
                                })),
                            )
                        }
                        WireMessage::ReadFileRequest(req) => {
                            let content = files.get(&req.path).map(|t| t.as_bytes().to_vec());
                            let error = content.is_none().then(|| format!("no {}", req.path));
                            (
                                format!("read {}", req.path),
                                Some(WireMessage::ReadFileResponse(ReadFileResponse {
                                    path: req.path,
                                    content,
                                    truncated: false,
                                    is_executable: Some(false),
                                    error,
                                })),
                            )
                        }
                        WireMessage::LspPayload(json) => {
                            let val: serde_json::Value =
                                serde_json::from_str(&json).unwrap_or_default();
                            let method = val["method"].as_str().unwrap_or_default().to_string();
                            let result = if method == "initialize" {
                                answer(&val)
                                    .or_else(|| Some(serde_json::json!({ "capabilities": {} })))
                            } else if val.get("id").is_none() {
                                None
                            } else {
                                answer(&val)
                            };
                            // A script that answers "__close__" has the gateway go away.
                            if result == Some(serde_json::json!("__close__")) {
                                log.lock()
                                    .expect("log")
                                    .push((connection, format!("close after {method}")));
                                break;
                            }
                            if let Some(target) = result
                                .as_ref()
                                .and_then(|r| r.as_str())
                                .and_then(|s| s.strip_prefix("__redirect__:"))
                            {
                                log.lock().expect("log").push((
                                    connection,
                                    format!("redirect after {method} to {target}"),
                                ));
                                let _ = framed
                                    .send(WireMessage::Redirect {
                                        target_addr: target.to_string(),
                                        reason: Some("rebalance".to_string()),
                                    })
                                    .await;
                                break;
                            }
                            let reply = result.map(|result| {
                                WireMessage::LspPayload(
                                    serde_json::json!({ "jsonrpc": "2.0", "id": val["id"], "result": result })
                                        .to_string(),
                                )
                            });
                            (format!("lsp {method}"), reply)
                        }
                        WireMessage::Ping => {
                            let ignore_ping =
                                answer(&serde_json::json!({"method": "test/checkPing"}))
                                    == Some(serde_json::json!("__ignore_ping__"));
                            if ignore_ping {
                                ("ping_ignored".to_string(), None)
                            } else {
                                ("ping".to_string(), Some(WireMessage::Pong))
                            }
                        }
                        WireMessage::Disconnect { .. } => break,
                        _ => ("other".to_string(), None),
                    };
                    log.lock().expect("log").push((connection, event));
                    if let Some(reply) = reply
                        && framed.send(reply).await.is_err()
                    {
                        break;
                    }
                }
            });
        }
    });
    (addr, seen)
}

/// One LSP message the editor side reads from `prod-code lsp`.
async fn read_lsp_message<R: tokio::io::AsyncBufRead + Unpin>(stdout: &mut R) -> serde_json::Value {
    let frame = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        prod_code_client::editor_files::read_frame(stdout),
    )
    .await
    .expect("an answer in time")
    .expect("read")
    .expect("a message");
    serde_json::from_str(&frame).expect("json")
}

/// `prod-code lsp --language go` asks for Go's server; a save reaches the node before the
/// server hears of it, since rust-analyzer checks on save (#332); and a definition the server
/// finds in a file only the node has is shown as a local read-only copy of it (#333).
#[tokio::test]
async fn lsp_asks_for_its_language_pushes_a_save_first_and_mirrors_node_files() {
    use tokio::io::AsyncWriteExt;
    let ws = make_workspace();
    let home = tempfile::tempdir().expect("home");
    let node_file = "/srv/toolchains/std/vec.rs";
    let (addr, seen) = recording_gateway(
        move |message| {
            (message["method"] == "textDocument/definition").then(|| {
                serde_json::json!([{
                    "uri": format!("file://{node_file}"),
                    "range": { "start": { "line": 0, "character": 11 }, "end": { "line": 0, "character": 14 } }
                }])
            })
        },
        HashMap::from([(node_file.to_string(), "pub struct Vec;\n".to_string())]),
    )
    .await;

    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args(["lsp", "--language", "go", "--remote", &addr.to_string()])
        .env("HOME", home.path())
        .env("XDG_CACHE_HOME", home.path().join(".cache"))
        .current_dir(ws.root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn lsp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().expect("stdout"));
    let send = |message: serde_json::Value| {
        let body = message.to_string();
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    };
    let uri = format!("file://{}", ws.path("src/lib.rs").display());
    stdin
        .write_all(send(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "capabilities": {} } })).as_bytes())
        .await
        .expect("initialize");
    read_lsp_message(&mut stdout).await;
    stdin
        .write_all(send(serde_json::json!({ "jsonrpc": "2.0", "method": "textDocument/didSave", "params": { "textDocument": { "uri": uri } } })).as_bytes())
        .await
        .expect("didSave");
    stdin
        .write_all(send(serde_json::json!({ "jsonrpc": "2.0", "id": 2, "method": "textDocument/definition", "params": { "textDocument": { "uri": uri }, "position": { "line": 0, "character": 12 } } })).as_bytes())
        .await
        .expect("definition");
    let definition = read_lsp_message(&mut stdout).await;
    drop(stdin);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), child.wait()).await;

    let shown = definition["result"][0]["uri"].as_str().unwrap_or_default();
    assert!(
        shown.contains("/prod-code/remote/") && shown.ends_with(node_file),
        "the node's file is named by its local copy: {definition}"
    );
    let copy = url::Url::parse(shown)
        .expect("uri")
        .to_file_path()
        .expect("path");
    assert_eq!(
        std::fs::read_to_string(&copy).expect("the copy"),
        "pub struct Vec;\n"
    );

    let seen = seen.lock().expect("log").clone();
    assert!(
        seen.iter()
            .any(|(connection, event)| *connection == 1 && event.contains("engine=go")),
        "the handshake asks for Go's server: {seen:?}"
    );
    let saved = seen
        .iter()
        .position(|(_, event)| event == "lsp textDocument/didSave")
        .expect("the save reaches the gateway");
    let initialized = seen
        .iter()
        .position(|(_, event)| event == "lsp initialize")
        .expect("initialize");
    assert!(
        seen[initialized..saved]
            .iter()
            .any(|(connection, event)| *connection > 1 && event.starts_with("sync")),
        "a sync lands between initialize and the save it precedes: {seen:?}"
    );
}

/// A save whose push to the node fails is held instead of reaching the server, which would
/// check the node's previous copy and never again (#1517); the editor is still told that the
/// save did not reach the node (#350).
#[tokio::test]
async fn lsp_tells_the_editor_when_a_save_did_not_reach_the_node() {
    use tokio::io::AsyncWriteExt;
    let ws = make_workspace();
    let home = tempfile::tempdir().expect("home");
    let (addr, seen) = recording_gateway_with(|_| None, HashMap::new(), false).await;

    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args(["lsp", "--remote", &addr.to_string()])
        .env("HOME", home.path())
        .env("XDG_CACHE_HOME", home.path().join(".cache"))
        .current_dir(ws.root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn lsp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().expect("stdout"));
    let send = |message: serde_json::Value| {
        let body = message.to_string();
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    };
    let uri = format!("file://{}", ws.path("src/lib.rs").display());
    stdin
        .write_all(send(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "capabilities": {} } })).as_bytes())
        .await
        .expect("initialize");
    read_lsp_message(&mut stdout).await;
    stdin
        .write_all(send(serde_json::json!({ "jsonrpc": "2.0", "method": "textDocument/didSave", "params": { "textDocument": { "uri": uri } } })).as_bytes())
        .await
        .expect("didSave");
    let warning = read_lsp_message(&mut stdout).await;
    drop(stdin);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), child.wait()).await;

    assert_eq!(warning["method"], "window/showMessage", "{warning}");
    assert_eq!(warning["params"]["type"], 2, "a warning: {warning}");
    let text = warning["params"]["message"].as_str().unwrap_or_default();
    assert!(text.contains("previous copy"), "{text}");
    let seen = seen.lock().expect("log").clone();
    assert!(
        !seen
            .iter()
            .any(|(_, event)| event == "lsp textDocument/didSave"),
        "a save whose file did not arrive waits for a sync that succeeds: {seen:?}"
    );
}

/// When the gateway goes away while the editor still talks to it, `prod-code lsp` says so on
/// stderr and exits with a failure at once, which an editor answers by starting it again; it
/// used to wait for the editor's next message and then exit 0 (#394).
#[tokio::test]
async fn lsp_fails_loudly_when_the_gateway_goes_away() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let ws = make_workspace();
    let home = tempfile::tempdir().expect("home");
    let (addr, _) = recording_gateway_with(
        |val| (val["method"] == "prod-code/goAway").then(|| serde_json::json!("__close__")),
        HashMap::new(),
        true,
    )
    .await;
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args(["lsp", "--remote", &addr.to_string()])
        .env("PROD_CODE_RECONNECT", "false")
        .env("HOME", home.path())
        .env("XDG_CACHE_HOME", home.path().join(".cache"))
        .current_dir(ws.root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lsp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().expect("stdout"));
    let mut stderr = child.stderr.take().expect("stderr");
    let send = |message: serde_json::Value| {
        let body = message.to_string();
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    };
    stdin
        .write_all(send(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "capabilities": {} } })).as_bytes())
        .await
        .expect("initialize");
    read_lsp_message(&mut stdout).await;
    stdin
        .write_all(send(serde_json::json!({ "jsonrpc": "2.0", "id": 2, "method": "prod-code/goAway", "params": {} })).as_bytes())
        .await
        .expect("the message after which the gateway goes");

    // The editor keeps its side open: the bridge must notice on its own.
    let status = tokio::time::timeout(std::time::Duration::from_secs(10), child.wait())
        .await
        .expect("it exits without waiting for the editor")
        .expect("status");
    let mut said = String::new();
    let _ = stderr.read_to_string(&mut said).await;
    assert!(!status.success(), "{status}: {said}");
    assert!(
        said.contains(&format!(
            "prod-code lsp: the gateway at {addr} closed the connection"
        )),
        "{said}"
    );
    drop(stdin);
}

/// When `--reconnect` is set, `prod-code lsp` survives a transient network disconnect,
/// reconnects in-process, re-establishes the handshake and session sync, and replays
/// LSP initialize, initialized, and open textDocument buffers to restore complete session state.
#[tokio::test]
async fn lsp_auto_reconnects_and_replays_state_on_transient_disconnect() {
    use tokio::io::AsyncWriteExt;
    let ws = make_workspace();
    let home = tempfile::tempdir().expect("home");
    let dropped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let dropped_clone = std::sync::Arc::clone(&dropped);
    let (addr, seen) = recording_gateway_with(
        move |val| {
            if val["method"] == "prod-code/dropOnce" {
                if !dropped_clone.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    Some(serde_json::json!("__close__"))
                } else {
                    Some(serde_json::json!({}))
                }
            } else if val["method"] == "textDocument/hover" {
                Some(serde_json::json!({ "contents": "mocked hover answer" }))
            } else {
                None
            }
        },
        HashMap::new(),
        true,
    )
    .await;

    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args(["lsp", "--remote", &addr.to_string(), "--reconnect"])
        .env("HOME", home.path())
        .env("XDG_CACHE_HOME", home.path().join(".cache"))
        .current_dir(ws.root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lsp");

    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().expect("stdout"));

    let send = |message: serde_json::Value| {
        let body = message.to_string();
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    };

    // 1. Initialize
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "capabilities": {} }
            }))
            .as_bytes(),
        )
        .await
        .expect("initialize");
    let init_resp = read_lsp_message(&mut stdout).await;
    assert_eq!(init_resp["id"], 1);

    // 2. Initialized notification
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "method": "initialized",
                "params": {}
            }))
            .as_bytes(),
        )
        .await
        .expect("initialized");

    // 3. Open a document
    let test_uri = format!("file://{}/src/lib.rs", ws.root().display());
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": test_uri,
                        "languageId": "rust",
                        "version": 1,
                        "text": "pub fn hello_world() {}\n"
                    }
                }
            }))
            .as_bytes(),
        )
        .await
        .expect("didOpen");

    // Give a brief moment for didOpen to reach gateway
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    // 4. Trigger disconnect on the gateway
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "prod-code/dropOnce",
                "params": {}
            }))
            .as_bytes(),
        )
        .await
        .expect("trigger dropOnce");

    // Give time for reconnect and state replay to complete
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    // 5. Send hover request over the reconnected connection
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "textDocument/hover",
                "params": {
                    "textDocument": { "uri": test_uri },
                    "position": { "line": 0, "character": 7 }
                }
            }))
            .as_bytes(),
        )
        .await
        .expect("hover over reconnected session");

    let hover_resp = read_lsp_message(&mut stdout).await;
    assert_eq!(hover_resp["id"], 3);
    assert_eq!(hover_resp["result"]["contents"], "mocked hover answer");

    // Verify replay in the gateway event log
    let events = seen.lock().expect("seen").clone();
    let lsp_events: Vec<(usize, String)> = events
        .into_iter()
        .filter(|(_, ev)| ev.starts_with("lsp "))
        .collect();

    // Check that we had at least two connections and state was replayed on connection 2
    let conn1_methods: Vec<String> = lsp_events
        .iter()
        .filter(|(c, _)| *c == 1)
        .map(|(_, ev)| ev.clone())
        .collect();
    let conn2_methods: Vec<String> = lsp_events
        .iter()
        .filter(|(c, _)| *c == 2)
        .map(|(_, ev)| ev.clone())
        .collect();

    assert!(
        conn1_methods.contains(&"lsp initialize".to_string()),
        "conn1 events: {conn1_methods:?}"
    );
    assert!(
        conn1_methods.contains(&"lsp textDocument/didOpen".to_string()),
        "conn1 events: {conn1_methods:?}"
    );

    assert!(
        conn2_methods.contains(&"lsp initialize".to_string()),
        "conn2 should replay initialize: {conn2_methods:?}"
    );
    assert!(
        conn2_methods.contains(&"lsp initialized".to_string()),
        "conn2 should replay initialized: {conn2_methods:?}"
    );
    assert!(
        conn2_methods.contains(&"lsp textDocument/didOpen".to_string()),
        "conn2 should replay didOpen: {conn2_methods:?}"
    );
    assert!(
        conn2_methods.contains(&"lsp textDocument/hover".to_string()),
        "conn2 should handle hover: {conn2_methods:?}"
    );

    drop(stdin);
    let status = tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
        .await
        .expect("child exits on stdin close")
        .expect("status");
    assert!(status.success());
}

async fn recording_tls_gateway_with<F>(
    answer: F,
    server_tls: prod_code_protocol::ServerTlsConfig,
) -> (SocketAddr, Seen)
where
    F: Fn(&serde_json::Value) -> Option<serde_json::Value> + Send + Sync + 'static,
{
    let answer = Arc::new(answer);
    let seen: Seen = Arc::default();
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind TLS gateway");
    let addr = listener.local_addr().expect("TLS gateway address");
    let server_config = server_tls.build().expect("build TLS gateway config");
    let log = Arc::clone(&seen);
    tokio::spawn(async move {
        let mut connections = 0;
        while let Ok((socket, _)) = listener.accept().await {
            connections += 1;
            let (answer, log, connection) = (Arc::clone(&answer), Arc::clone(&log), connections);
            let server_config = Arc::clone(&server_config);
            tokio::spawn(async move {
                let Ok(stream) =
                    prod_code_protocol::tls::upgrade_server_stream(socket, server_config).await
                else {
                    return;
                };
                let mut framed = Framed::new(
                    prod_code_protocol::AnyStream::TlsServer(stream),
                    ProdCodeCodec::new(),
                );
                while let Some(Ok(message)) = framed.next().await {
                    let (event, reply) = match message {
                        WireMessage::ClusterRequest => (
                            "cluster".to_string(),
                            Some(WireMessage::ClusterResponse(ClusterResponse {
                                this_node: addr.to_string(),
                                nodes: Vec::new(),
                            })),
                        ),
                        WireMessage::StatusRequest => (
                            "status".to_string(),
                            Some(WireMessage::StatusResponse(StatusResponse {
                                detected_engines: vec!["rust".to_string()],
                                ..Default::default()
                            })),
                        ),
                        WireMessage::SyncProbeRequest(request) => (
                            format!("probe {}", request.base_workspace_name.unwrap_or_default()),
                            Some(WireMessage::SyncProbeResponse(SyncProbeResponse {
                                server_workspace_root: request.client_workspace_root,
                                seeded: false,
                                files_deleted: 0,
                                missing: Vec::new(),
                            })),
                        ),
                        WireMessage::SyncRequest(request) => (
                            format!(
                                "sync {}",
                                request
                                    .files
                                    .iter()
                                    .map(|file| file.relative_path.as_str())
                                    .collect::<Vec<_>>()
                                    .join(",")
                            ),
                            Some(WireMessage::SyncResponse(SyncResponse {
                                server_workspace_root: request.client_workspace_root,
                                files_updated: request.files.len(),
                                files_deleted: 0,
                                bytes_transferred: 0,
                                duration_ms: 1,
                                workspace_was_fresh: false,
                                stale_paths: Vec::new(),
                            })),
                        ),
                        WireMessage::HandshakeRequest(request) => (
                            format!(
                                "handshake {} engine={} purpose={}",
                                request.base_workspace_name.unwrap_or_default(),
                                request.preferred_engine.unwrap_or_default(),
                                request.purpose.unwrap_or_default()
                            ),
                            Some(WireMessage::HandshakeResponse(HandshakeResponse {
                                protocol_version: PROTOCOL_VERSION,
                                server_pid: std::process::id(),
                                session_id: connection as u64,
                                server_workspace_root: request.client_workspace_root,
                                detected_engine: "rust".to_string(),
                                stale_paths: Vec::new(),
                                engine_age_ms: None,
                                index_gated: false,
                                capabilities: None,
                            })),
                        ),
                        WireMessage::LspPayload(json) => {
                            let value: serde_json::Value =
                                serde_json::from_str(&json).unwrap_or_default();
                            let method = value["method"].as_str().unwrap_or_default().to_string();
                            let result = if method == "initialize" {
                                answer(&value)
                                    .or_else(|| Some(serde_json::json!({ "capabilities": {} })))
                            } else if value.get("id").is_none() {
                                None
                            } else {
                                answer(&value)
                            };
                            if let Some(target) = result
                                .as_ref()
                                .and_then(|result| result.as_str())
                                .and_then(|result| result.strip_prefix("__redirect__:"))
                            {
                                log.lock().expect("TLS gateway log").push((
                                    connection,
                                    format!("redirect after {method} to {target}"),
                                ));
                                let _ = framed
                                    .send(WireMessage::Redirect {
                                        target_addr: target.to_string(),
                                        reason: Some("rebalance".to_string()),
                                    })
                                    .await;
                                break;
                            }
                            let reply = result.map(|result| {
                                WireMessage::LspPayload(
                                    serde_json::json!({
                                        "jsonrpc": "2.0",
                                        "id": value["id"],
                                        "result": result
                                    })
                                    .to_string(),
                                )
                            });
                            (format!("lsp {method}"), reply)
                        }
                        WireMessage::Ping => ("ping".to_string(), Some(WireMessage::Pong)),
                        WireMessage::Disconnect { .. } => break,
                        _ => ("other".to_string(), None),
                    };
                    log.lock()
                        .expect("TLS gateway log")
                        .push((connection, event));
                    if let Some(reply) = reply
                        && framed.send(reply).await.is_err()
                    {
                        break;
                    }
                }
            });
        }
    });
    (addr, seen)
}

/// The node that the client keeps for `root`.
fn remembered(home: &std::path::Path, root: &std::path::Path) -> Option<SocketAddr> {
    let identity = prod_code_mcp::sync::workspace_identity(root);
    let name = identity.base.unwrap_or(identity.name);
    let file = home.join(".local/share/prod_code/placement.json");
    prod_code_mcp::cluster::PlacementStore::at(file).remembered(&name)
}

fn remember_lsp_fixture(home: &std::path::Path, root: &std::path::Path, addr: SocketAddr) {
    let identity = prod_code_mcp::sync::workspace_identity(root);
    let name = identity.base.unwrap_or(identity.name);
    let directory = home.join(".local/share/prod_code");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(
        directory.join("placement.json"),
        serde_json::to_vec(&serde_json::json!({
            "workspaces": { name: addr.to_string() }
        }))
        .unwrap(),
    )
    .unwrap();
}

/// An authenticated redirect reconnects even when transient reconnects are disabled,
/// and only the TLS-authenticated target receives sync on a separate post-handshake connection.
#[tokio::test]
async fn lsp_mid_session_redirect_reconnects_to_authenticated_target_without_flag() {
    use tokio::io::AsyncWriteExt;

    let ws = make_workspace();
    let home = tempfile::tempdir().expect("home");
    let mut ca_params = rcgen::CertificateParams::default();
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca_key = rcgen::KeyPair::generate().expect("CA key");
    let ca_cert = ca_params.self_signed(&ca_key).expect("CA cert");
    let server_params = rcgen::CertificateParams::new(vec!["localhost".to_string()])
        .expect("server certificate params");
    let server_key = rcgen::KeyPair::generate().expect("server key");
    let server_cert = server_params
        .signed_by(
            &server_key,
            &rcgen::Issuer::from_params(&ca_params, &ca_key),
        )
        .expect("server certificate");
    let ca_path = home.path().join("test-ca.pem");
    std::fs::write(&ca_path, ca_cert.pem()).expect("write test CA");
    let server_tls = prod_code_protocol::ServerTlsConfig::new(
        vec![rustls_pki_types::CertificateDer::from(
            server_cert.der().to_vec(),
        )],
        rustls_pki_types::PrivateKeyDer::Pkcs8(rustls_pki_types::PrivatePkcs8KeyDer::from(
            server_key.serialize_der(),
        )),
    );

    let (target_addr, target_events) = recording_tls_gateway_with(
        |value| {
            if value["method"] == "textDocument/hover" {
                Some(serde_json::json!({ "contents": "hover from trusted target" }))
            } else {
                None
            }
        },
        server_tls.clone(),
    )
    .await;
    let target_addr_string = target_addr.to_string();
    let (initial_addr, _) = recording_tls_gateway_with(
        move |value| {
            if value["method"] == "prod-code/dropOnce" {
                Some(serde_json::json!(format!(
                    "__redirect__:{target_addr_string}"
                )))
            } else {
                None
            }
        },
        server_tls,
    )
    .await;

    remember_lsp_fixture(home.path(), &ws.root(), initial_addr);
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args(["lsp", "--remote", &format!("{initial_addr},{target_addr}")])
        .env("PROD_CODE_RECONNECT", "false")
        .env("HOME", home.path())
        .env("XDG_CACHE_HOME", home.path().join(".cache"))
        .env("PROD_CODE_TLS_MODE", "auto")
        .env("PROD_CODE_TLS_CA", &ca_path)
        .env("PROD_CODE_TLS_SERVER_NAME", "localhost")
        .env_remove("PROD_CODE_TLS_PIN")
        .env_remove("PROD_CODE_TLS_CERT")
        .env_remove("PROD_CODE_TLS_KEY")
        .env_remove("PROD_CODE_AUTH_TOKEN")
        .env_remove("PROD_CODE_AUTH_TOKEN_FILE")
        .current_dir(ws.root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn LSP client");

    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().expect("stdout"));
    let send = |message: serde_json::Value| {
        let body = message.to_string();
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    };

    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "capabilities": {} }
            }))
            .as_bytes(),
        )
        .await
        .expect("initialize");
    let init_response = read_lsp_message(&mut stdout).await;
    assert_eq!(init_response["id"], 1);

    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "method": "initialized",
                "params": {}
            }))
            .as_bytes(),
        )
        .await
        .expect("initialized");
    let uri = format!("file://{}/src/lib.rs", ws.root().display());
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": uri,
                        "languageId": "rust",
                        "version": 1,
                        "text": "pub fn hello_world() {}\n"
                    }
                }
            }))
            .as_bytes(),
        )
        .await
        .expect("didOpen");
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "prod-code/dropOnce",
                "params": {}
            }))
            .as_bytes(),
        )
        .await
        .expect("trigger redirect");

    let restored = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let seen = target_events.lock().expect("target log").clone();
            if seen.iter().enumerate().any(|(index, (connection, event))| {
                (event.starts_with("sync ") || event.starts_with("probe "))
                    && seen[..index].iter().any(|(earlier, event)| {
                        earlier != connection && event.starts_with("handshake ")
                    })
            }) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    if restored.is_err() {
        child.start_kill().expect("stop failed fixture child");
        let output = child
            .wait_with_output()
            .await
            .expect("reap failed fixture child");
        panic!(
            "authenticated redirect did not restore: events={:?}; stderr={}",
            target_events.lock().unwrap(),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "textDocument/hover",
                "params": {
                    "textDocument": { "uri": uri },
                    "position": { "line": 0, "character": 7 }
                }
            }))
            .as_bytes(),
        )
        .await
        .expect("hover after authenticated redirect");
    let hover_response = read_lsp_message(&mut stdout).await;
    assert_eq!(hover_response["id"], 3);
    assert_eq!(
        hover_response["result"]["contents"],
        "hover from trusted target"
    );

    let seen = target_events.lock().expect("target log").clone();
    let handshake_index = seen
        .iter()
        .position(|(_, event)| event.starts_with("handshake "))
        .expect("target must receive handshake");
    let sync_index = seen
        .iter()
        .enumerate()
        .find_map(|(index, (connection, event))| {
            (index > handshake_index
                && (event.starts_with("sync ") || event.starts_with("probe "))
                && *connection != seen[handshake_index].0)
                .then_some(index)
        })
        .expect("target must receive sync on a separate connection after handshake");
    assert!(handshake_index < sync_index, "{seen:?}");
    assert_eq!(remembered(home.path(), &ws.root()), Some(target_addr));

    drop(stdin);
    let status = tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
        .await
        .expect("child exits on stdin close")
        .expect("child status");
    assert!(status.success());
}

/// A plaintext redirected gateway must never receive a handshake or workspace sync,
/// even when the editor has not enabled transient-disconnect reconnects.
#[tokio::test]
async fn lsp_mid_session_redirect_rejects_unauthenticated_target() {
    use tokio::io::AsyncWriteExt;
    let ws = make_workspace();
    let home = tempfile::tempdir().expect("home");

    // Gateway 2 (redirect target)
    let (addr2, seen2) = recording_gateway_with(
        |val| {
            if val["method"] == "textDocument/hover" {
                Some(serde_json::json!({ "contents": "hover from target gateway" }))
            } else {
                None
            }
        },
        HashMap::new(),
        true,
    )
    .await;

    // Gateway 1 (initial gateway, redirects on dropOnce)
    let target_addr_str = addr2.to_string();
    let (addr1, _seen1) = recording_gateway_with(
        move |val| {
            if val["method"] == "prod-code/dropOnce" {
                Some(serde_json::json!(format!("__redirect__:{target_addr_str}")))
            } else {
                None
            }
        },
        HashMap::new(),
        true,
    )
    .await;

    remember_lsp_fixture(home.path(), &ws.root(), addr1);
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args(["lsp", "--remote", &format!("{addr1},{addr2}")])
        .env("PROD_CODE_RECONNECT", "false")
        .env("HOME", home.path())
        .env("XDG_CACHE_HOME", home.path().join(".cache"))
        .env("PROD_CODE_TLS_MODE", "auto")
        .env_remove("PROD_CODE_TLS_CA")
        .env_remove("PROD_CODE_TLS_PIN")
        .env_remove("PROD_CODE_TLS_CERT")
        .env_remove("PROD_CODE_TLS_KEY")
        .env_remove("PROD_CODE_TLS_SERVER_NAME")
        .env_remove("PROD_CODE_AUTH_TOKEN")
        .env_remove("PROD_CODE_AUTH_TOKEN_FILE")
        .current_dir(ws.root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lsp");

    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().expect("stdout"));

    let send = |message: serde_json::Value| {
        let body = message.to_string();
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    };

    // 1. Initialize
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "capabilities": {} }
            }))
            .as_bytes(),
        )
        .await
        .expect("initialize");
    let init_resp = read_lsp_message(&mut stdout).await;
    assert_eq!(init_resp["id"], 1);

    // 2. Initialized notification
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "method": "initialized",
                "params": {}
            }))
            .as_bytes(),
        )
        .await
        .expect("initialized");

    // 3. Open a document
    let test_uri = format!("file://{}/src/lib.rs", ws.root().display());
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": test_uri,
                        "languageId": "rust",
                        "version": 1,
                        "text": "pub fn hello_world() {}\n"
                    }
                }
            }))
            .as_bytes(),
        )
        .await
        .expect("didOpen");

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    // 4. Trigger mid-session redirect on gateway 1
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "prod-code/dropOnce",
                "params": {}
            }))
            .as_bytes(),
        )
        .await
        .expect("trigger redirect");

    tokio::time::sleep(std::time::Duration::from_millis(500)).await;

    if tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
        .await
        .is_err()
    {
        child.start_kill().expect("stop failed fixture child");
        let output = child
            .wait_with_output()
            .await
            .expect("reap failed fixture child");
        panic!(
            "unauthenticated redirect did not exit: initial={:?}; target={:?}; stderr={}",
            _seen1.lock().unwrap(),
            seen2.lock().unwrap(),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let output = child.wait_with_output().await.expect("client status");
    drop(stdin);
    drop(stdout);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("refusing gateway redirect without server-authenticated TLS"),
        "redirect refusal should explain the missing server authentication: {stderr}"
    );
    let target_events = seen2.lock().expect("seen2").clone();
    assert!(
        target_events.is_empty(),
        "unauthenticated redirect target must not receive a handshake or workspace sync: {target_events:?}"
    );
    assert_eq!(remembered(home.path(), &ws.root()), Some(addr1));
}

/// When `--watchdog-secs` is set, `prod-code lsp` sends non-blocking idle pings
/// without interfering with the editor stream.
#[tokio::test]
async fn lsp_watchdog_pings_idle_session_periodically() {
    use tokio::io::AsyncWriteExt;
    let ws = make_workspace();
    let home = tempfile::tempdir().expect("home");
    let (addr, seen) =
        recording_gateway_with(|_| Some(serde_json::json!({})), HashMap::new(), true).await;

    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args(["lsp", "--remote", &addr.to_string(), "--watchdog-secs", "1"])
        .env("HOME", home.path())
        .env("XDG_CACHE_HOME", home.path().join(".cache"))
        .current_dir(ws.root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn lsp");

    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().expect("stdout"));

    let send = |message: serde_json::Value| {
        let body = message.to_string();
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    };

    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "capabilities": {} }
            }))
            .as_bytes(),
        )
        .await
        .expect("initialize");
    let _ = read_lsp_message(&mut stdout).await;

    // Wait 2.2 seconds for at least one watchdog ping (watchdog_secs = 1)
    tokio::time::sleep(std::time::Duration::from_millis(2200)).await;

    let events = seen.lock().expect("seen").clone();
    let pings = events.into_iter().filter(|(_, ev)| ev == "ping").count();
    assert!(pings >= 1, "expected at least 1 watchdog ping, saw {pings}");

    drop(stdin);
    let status = tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
        .await
        .expect("child exits on stdin close")
        .expect("status");
    assert!(status.success());
}

#[tokio::test]
async fn lsp_stale_in_flight_requests_allow_a_fresh_editor_retry_after_reconnect() {
    use tokio::io::AsyncWriteExt;
    let ws = make_workspace();
    let home = tempfile::tempdir().expect("home");
    let dropped_once = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let dropped_once_clone = std::sync::Arc::clone(&dropped_once);

    let (addr, seen) = recording_gateway_with(
        move |val| {
            if val["method"] == "textDocument/hover" {
                if !dropped_once_clone.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    Some(serde_json::json!("__close__"))
                } else {
                    Some(serde_json::json!({ "contents": "replayed hover success" }))
                }
            } else {
                None
            }
        },
        HashMap::new(),
        true,
    )
    .await;

    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args(["lsp", "--remote", &addr.to_string(), "--reconnect"])
        .env("HOME", home.path())
        .env("XDG_CACHE_HOME", home.path().join(".cache"))
        .current_dir(ws.root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lsp");

    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().expect("stdout"));

    let send = |message: serde_json::Value| {
        let body = message.to_string();
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    };

    // 1. Initialize
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "capabilities": {} }
            }))
            .as_bytes(),
        )
        .await
        .expect("initialize");
    let init_resp = read_lsp_message(&mut stdout).await;
    assert_eq!(init_resp["id"], 1);

    // 2. Open document
    let test_uri = format!("file://{}/src/lib.rs", ws.root().display());
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": test_uri,
                        "languageId": "rust",
                        "version": 1,
                        "text": "pub fn hello_world() {}\n"
                    }
                }
            }))
            .as_bytes(),
        )
        .await
        .expect("didOpen");

    // 3. Send hover request with id 42. Conn 1 will drop without replying!
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 42,
                "method": "textDocument/hover",
                "params": {
                    "textDocument": { "uri": test_uri },
                    "position": { "line": 0, "character": 7 }
                }
            }))
            .as_bytes(),
        )
        .await
        .expect("hover");

    // The interrupted request is stale; the editor receives its error after state restoration.
    let hover_resp = read_lsp_message(&mut stdout).await;
    assert_eq!(hover_resp["id"], 42);
    assert_eq!(hover_resp["error"]["code"], -32801, "{hover_resp}");
    assert!(hover_resp.get("result").is_none(), "{hover_resp}");
    assert!(
        !seen
            .lock()
            .unwrap()
            .iter()
            .any(|(connection, event)| *connection == 2 && event == "lsp textDocument/hover")
    );
    // The editor retries using a new request ID against restored documents.
    stdin.write_all(send(serde_json::json!({
        "jsonrpc": "2.0", "id": 43, "method": "textDocument/hover",
        "params": { "textDocument": { "uri": test_uri }, "position": { "line": 0, "character": 7 } }
    })).as_bytes()).await.expect("fresh hover retry");
    let fresh_hover = read_lsp_message(&mut stdout).await;
    assert_eq!(fresh_hover["id"], 43, "{fresh_hover}");
    assert_eq!(
        fresh_hover["result"]["contents"], "replayed hover success",
        "{fresh_hover}"
    );

    let events = seen.lock().expect("seen").clone();
    let conn2_events: Vec<String> = events
        .iter()
        .filter(|(c, _)| *c == 2)
        .map(|(_, ev)| ev.clone())
        .collect();
    assert!(
        conn2_events.contains(&"lsp textDocument/hover".to_string()),
        "conn2 events should contain replayed hover: {conn2_events:?}"
    );

    drop(stdin);
    let status = tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
        .await
        .expect("child exits")
        .expect("status");
    assert!(status.success());
}

#[tokio::test]
async fn lsp_non_idempotent_requests_are_not_replayed_on_reconnect_and_return_error() {
    use tokio::io::AsyncWriteExt;
    let ws = make_workspace();
    let home = tempfile::tempdir().expect("home");
    let dropped_once = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let dropped_once_clone = std::sync::Arc::clone(&dropped_once);

    let (addr, seen) = recording_gateway_with(
        move |val| {
            if val["method"] == "workspace/executeCommand" {
                if !dropped_once_clone.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    Some(serde_json::json!("__close__"))
                } else {
                    Some(serde_json::json!({ "result": "command executed" }))
                }
            } else if val["method"] == "textDocument/hover" {
                Some(serde_json::json!({ "contents": "hover ok" }))
            } else {
                None
            }
        },
        HashMap::new(),
        true,
    )
    .await;

    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args(["lsp", "--remote", &addr.to_string(), "--reconnect"])
        .env("HOME", home.path())
        .env("XDG_CACHE_HOME", home.path().join(".cache"))
        .current_dir(ws.root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lsp");

    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().expect("stdout"));

    let send = |message: serde_json::Value| {
        let body = message.to_string();
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    };

    // 1. Initialize
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "capabilities": {} }
            }))
            .as_bytes(),
        )
        .await
        .expect("initialize");
    let init_resp = read_lsp_message(&mut stdout).await;
    assert_eq!(init_resp["id"], 1);

    // 2. Open document
    let test_uri = format!("file://{}/src/lib.rs", ws.root().display());
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": test_uri,
                        "languageId": "rust",
                        "version": 1,
                        "text": "pub fn hello_world() {}\n"
                    }
                }
            }))
            .as_bytes(),
        )
        .await
        .expect("didOpen");

    // 3. Send non-idempotent request (workspace/executeCommand) with id 77. Conn 1 will drop without replying!
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 77,
                "method": "workspace/executeCommand",
                "params": {
                    "command": "custom.mutate",
                    "arguments": []
                }
            }))
            .as_bytes(),
        )
        .await
        .expect("executeCommand");

    // Editor should receive an explicit error response for id 77 instead of duplicating the side-effecting command!
    let cmd_resp = read_lsp_message(&mut stdout).await;
    assert_eq!(cmd_resp["id"], 77);
    assert_eq!(cmd_resp["error"]["code"], -32097);
    let msg = cmd_resp["error"]["message"].as_str().expect("message");
    assert!(
        msg.contains("non-idempotent operation was not retried"),
        "error message should indicate non-idempotent operation was not retried, got: {msg}"
    );

    // Verify conn2 never received workspace/executeCommand
    let events = seen.lock().expect("seen").clone();
    let conn2_events: Vec<String> = events
        .iter()
        .filter(|(c, _)| *c == 2)
        .map(|(_, ev)| ev.clone())
        .collect();
    assert!(
        !conn2_events.contains(&"lsp workspace/executeCommand".to_string()),
        "conn2 should NOT receive non-idempotent workspace/executeCommand replay: {conn2_events:?}"
    );

    // Verify session remains fully operational by sending a subsequent hover
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 78,
                "method": "textDocument/hover",
                "params": {
                    "textDocument": { "uri": test_uri },
                    "position": { "line": 0, "character": 7 }
                }
            }))
            .as_bytes(),
        )
        .await
        .expect("hover");

    let hover_resp = read_lsp_message(&mut stdout).await;
    assert_eq!(hover_resp["id"], 78);
    assert_eq!(hover_resp["result"]["contents"], "hover ok");

    drop(stdin);
    let status = tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
        .await
        .expect("child exits")
        .expect("status");
    assert!(status.success());
}

#[tokio::test]
async fn lsp_initialize_response_is_forwarded_after_reconnect() {
    let ws = make_workspace();
    let home = tempfile::tempdir().expect("home");
    let dropped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let dropped_clone = std::sync::Arc::clone(&dropped);
    let (addr, seen) = recording_gateway_with(
        move |val| {
            if val["method"] == "initialize"
                && !dropped_clone.swap(true, std::sync::atomic::Ordering::Relaxed)
            {
                Some(serde_json::json!("__close__"))
            } else {
                None
            }
        },
        HashMap::new(),
        true,
    )
    .await;

    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args(["lsp", "--remote", &addr.to_string(), "--reconnect"])
        .env("HOME", home.path())
        .env("XDG_CACHE_HOME", home.path().join(".cache"))
        .current_dir(ws.root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lsp");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().expect("stdout"));
    let request = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 41,
        "method": "initialize",
        "params": { "capabilities": {} }
    });
    let body = request.to_string();
    let frame = format!("Content-Length: {}\r\n\r\n{body}", body.len());
    tokio::io::AsyncWriteExt::write_all(&mut stdin, frame.as_bytes())
        .await
        .expect("initialize");

    let response = read_lsp_message(&mut stdout).await;
    assert_eq!(response["id"], 41);
    assert_eq!(response["result"]["capabilities"], serde_json::json!({}));

    drop(stdin);
    let status = tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
        .await
        .expect("child exits on stdin close")
        .expect("status");
    assert!(status.success());
    let events = seen.lock().expect("seen").clone();
    assert!(
        events
            .iter()
            .any(|(connection, event)| *connection == 1 && event == "close after initialize")
    );
    assert!(
        events
            .iter()
            .any(|(connection, event)| *connection == 2 && event == "lsp initialize")
    );
}

#[tokio::test]
async fn lsp_did_change_is_not_duplicated_on_reconnect_replay() {
    use tokio::io::AsyncWriteExt;
    let ws = make_workspace();
    let home = tempfile::tempdir().expect("home");
    let dropped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let dropped_clone = std::sync::Arc::clone(&dropped);

    let (addr, seen) = recording_gateway_with(
        move |val| {
            if val["method"] == "prod-code/dropOnce" {
                if !dropped_clone.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    Some(serde_json::json!("__close__"))
                } else {
                    Some(serde_json::json!({}))
                }
            } else if val["method"] == "textDocument/hover" {
                Some(serde_json::json!({ "contents": "ok" }))
            } else {
                None
            }
        },
        HashMap::new(),
        true,
    )
    .await;

    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args(["lsp", "--remote", &addr.to_string(), "--reconnect"])
        .env("HOME", home.path())
        .env("XDG_CACHE_HOME", home.path().join(".cache"))
        .current_dir(ws.root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lsp");

    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().expect("stdout"));

    let send = |message: serde_json::Value| {
        let body = message.to_string();
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    };

    // 1. Initialize
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "capabilities": {} }
            }))
            .as_bytes(),
        )
        .await
        .expect("initialize");
    let _ = read_lsp_message(&mut stdout).await;
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "method": "initialized",
                "params": {}
            }))
            .as_bytes(),
        )
        .await
        .expect("initialized");

    // 2. Open document with "ab"
    let test_uri = format!("file://{}/src/lib.rs", ws.root().display());
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": test_uri,
                        "languageId": "rust",
                        "version": 1,
                        "text": "ab"
                    }
                }
            }))
            .as_bytes(),
        )
        .await
        .expect("didOpen");

    // 3. Send incremental change: replace range 1..1 with "X" -> text becomes "aXb"
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": test_uri, "version": 2 },
                    "contentChanges": [{
                        "range": {
                            "start": { "line": 0, "character": 1 },
                            "end": { "line": 0, "character": 1 }
                        },
                        "text": "X"
                    }]
                }
            }))
            .as_bytes(),
        )
        .await
        .expect("didChange");

    // 4. Drop connection
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "prod-code/dropOnce",
                "params": {}
            }))
            .as_bytes(),
        )
        .await
        .expect("dropOnce");

    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    // 5. Send hover on conn 2
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "textDocument/hover",
                "params": {
                    "textDocument": { "uri": test_uri },
                    "position": { "line": 0, "character": 1 }
                }
            }))
            .as_bytes(),
        )
        .await
        .expect("hover");

    let hover_resp = read_lsp_message(&mut stdout).await;
    assert_eq!(hover_resp["id"], 3);

    // Verify conn 2 replayed didOpen and DID NOT send didChange again!
    let events = seen.lock().expect("seen").clone();
    let conn2_events: Vec<String> = events
        .iter()
        .filter(|(c, _)| *c == 2)
        .map(|(_, ev)| ev.clone())
        .collect();
    assert!(
        conn2_events.contains(&"lsp textDocument/didOpen".to_string()),
        "conn2 must replay didOpen"
    );
    assert!(
        !conn2_events.contains(&"lsp textDocument/didChange".to_string()),
        "conn2 must NOT duplicate didChange after state replay: {conn2_events:?}"
    );

    drop(stdin);
    let status = tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
        .await
        .expect("child exits")
        .expect("status");
    assert!(status.success());
}

#[tokio::test]
async fn lsp_watchdog_reconnects_when_pong_deadline_expires() {
    use tokio::io::AsyncWriteExt;
    let ws = make_workspace();
    let home = tempfile::tempdir().expect("home");

    let ignore_pings = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ignore_pings_clone = std::sync::Arc::clone(&ignore_pings);

    let (addr, seen) = recording_gateway_with(
        move |val| {
            if val["method"] == "test/checkPing" {
                if ignore_pings_clone.load(std::sync::atomic::Ordering::Relaxed) {
                    Some(serde_json::json!("__ignore_ping__"))
                } else {
                    None
                }
            } else if val["method"] == "textDocument/hover" {
                Some(serde_json::json!({ "contents": "hover after pong recovery" }))
            } else {
                None
            }
        },
        HashMap::new(),
        true,
    )
    .await;

    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args([
            "lsp",
            "--remote",
            &addr.to_string(),
            "--reconnect",
            "--watchdog-secs",
            "1",
        ])
        .env("HOME", home.path())
        .env("XDG_CACHE_HOME", home.path().join(".cache"))
        .current_dir(ws.root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn lsp");

    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().expect("stdout"));

    let send = |message: serde_json::Value| {
        let body = message.to_string();
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    };

    // 1. Initialize
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "capabilities": {} }
            }))
            .as_bytes(),
        )
        .await
        .expect("initialize");
    let _ = read_lsp_message(&mut stdout).await;

    // 2. Start ignoring pings to simulate dead/blackholed TCP connection
    ignore_pings.store(true, std::sync::atomic::Ordering::Relaxed);

    // 3. Wait 2.5 seconds (interval = 1s, deadline = 1s, plus reconnect time)
    tokio::time::sleep(std::time::Duration::from_millis(2500)).await;

    // Now resume normal pings on conn 2
    ignore_pings.store(false, std::sync::atomic::Ordering::Relaxed);

    // 4. Send hover request over the reconnected session
    let test_uri = format!("file://{}/src/lib.rs", ws.root().display());
    stdin
        .write_all(
            send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/hover",
                "params": {
                    "textDocument": { "uri": test_uri },
                    "position": { "line": 0, "character": 0 }
                }
            }))
            .as_bytes(),
        )
        .await
        .expect("hover");

    let hover_resp = read_lsp_message(&mut stdout).await;
    assert_eq!(hover_resp["id"], 2);
    assert_eq!(
        hover_resp["result"]["contents"],
        "hover after pong recovery"
    );

    let events = seen.lock().expect("seen").clone();
    let connections: std::collections::HashSet<usize> = events.iter().map(|(c, _)| *c).collect();
    assert!(
        connections.len() >= 2,
        "watchdog pong timeout must have triggered a reconnect (connections: {connections:?})"
    );

    drop(stdin);
    let status = tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
        .await
        .expect("child exits")
        .expect("status");
    assert!(status.success());
}

/// With no node to reach, `prod-code lsp` answers the editor's `initialize` with the reason
/// instead of exiting before the editor asks, which an editor reports only as "server shut
/// down" (#338). One address fails at the connection; several fail at placement, which found no
/// node alive, as a cluster does when the editor's app may not reach the network.
#[tokio::test]
async fn lsp_tells_the_editor_why_it_could_not_start() {
    use tokio::io::AsyncWriteExt;
    let ws = make_workspace();
    // Nothing listens on ports 1 and 2.
    for remotes in ["127.0.0.1:1", "127.0.0.1:1,127.0.0.1:2"] {
        let home = tempfile::tempdir().expect("home");
        let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
            .args(["lsp", "--remote", remotes])
            .env("HOME", home.path())
            .current_dir(ws.root())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn lsp");
        let mut stdin = child.stdin.take().expect("stdin");
        let mut stdout = tokio::io::BufReader::new(child.stdout.take().expect("stdout"));
        let init = r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"capabilities":{}}}"#;
        stdin
            .write_all(format!("Content-Length: {}\r\n\r\n{init}", init.len()).as_bytes())
            .await
            .expect("initialize");
        let answer = read_lsp_message(&mut stdout).await;
        assert_eq!(answer["id"], 0, "{remotes}: {answer}");
        let message = answer["error"]["message"].as_str().unwrap_or_default();
        assert!(
            message.starts_with("prod-code lsp could not start:")
                && message.contains("127.0.0.1:1"),
            "{remotes}: the reason reaches the editor: {answer}"
        );
        let exit = r#"{"jsonrpc":"2.0","method":"exit"}"#;
        stdin
            .write_all(format!("Content-Length: {}\r\n\r\n{exit}", exit.len()).as_bytes())
            .await
            .expect("exit");
        let status = tokio::time::timeout(std::time::Duration::from_secs(10), child.wait())
            .await
            .expect("it exits on exit")
            .expect("status");
        assert!(status.success(), "{remotes}: {status}");
    }
}

/// `prod-code test --path crates/b` runs the tests of that member only, as `code_test {path}`
/// does; without it, the run is the current directory's (#323).
#[tokio::test]
async fn test_runs_in_the_crate_its_path_names() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[workspace]\nmembers = [\"crates/a\", \"crates/b\"]\nresolver = \"2\"\n",
        ),
        (
            "crates/a/Cargo.toml",
            "[package]\nname = \"alpha\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("crates/a/src/lib.rs", "pub fn a() {}\n"),
        (
            "crates/b/Cargo.toml",
            "[package]\nname = \"beta\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("crates/b/src/lib.rs", "pub fn b() {}\n"),
    ]);
    let (addr, seen) = recording_gateway(|_| None, HashMap::new()).await;
    let run = |args: &'static [&'static str]| {
        let home = tempfile::tempdir().expect("home");
        let root = ws.root();
        async move {
            tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
                .args(args)
                .args(["--remote", &addr.to_string()])
                .env("HOME", home.path())
                .current_dir(root)
                .output()
                .await
                .expect("run prod-code")
        }
    };
    let scoped = run(&["test", "--path", "crates/b"]).await;
    assert!(scoped.status.success(), "{}", stderr_of(&scoped));
    let whole = run(&["test"]).await;
    assert!(whole.status.success(), "{}", stderr_of(&whole));
    let missing = run(&["test", "--path", "crates/nowhere"]).await;
    assert!(
        stderr_of(&missing).contains("crates/nowhere does not exist"),
        "{}",
        stderr_of(&missing)
    );

    let execs: Vec<String> = seen
        .lock()
        .expect("log")
        .iter()
        .filter(|(_, event)| event.starts_with("exec "))
        .map(|(_, event)| event.clone())
        .collect();
    assert_eq!(execs.len(), 2, "{execs:?}");
    assert!(execs[0].contains("beta"), "the member's tests: {execs:?}");
    assert!(
        !execs[1].contains("beta"),
        "the whole workspace's: {execs:?}"
    );
}

/// `status` probes the node the checkout is placed on, not the first address configured,
/// which is often a local default that runs nothing (#329).
#[tokio::test]
async fn status_probes_the_node_the_checkout_is_placed_on() {
    let ws = make_workspace();
    let gw = MockGateway::start(|_, _| serde_json::Value::Null).await;
    let home = tempfile::tempdir().expect("home");
    let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args(["--remote", &format!("127.0.0.1:1,{}", gw.addr), "status"])
        .env_remove("PROD_CODE_REMOTE")
        .env("HOME", home.path())
        .current_dir(ws.root())
        .output()
        .await
        .expect("run prod-code");
    assert!(
        out.status.success(),
        "{}{}",
        stdout_of(&out),
        stderr_of(&out)
    );
    assert!(
        !stderr_of(&out).contains("127.0.0.1:1"),
        "{}",
        stderr_of(&out)
    );
}

#[tokio::test]
async fn cli_assist_refuses_invalid_positions_and_backwards_selections() {
    let ws = make_workspace();
    let path = ws.path("src/lib.rs");
    let before = std::fs::read_to_string(&path).unwrap();
    let old = before.clone();
    let server_path = path.clone();
    let gw = MockGateway::start(move |method, _| match method {
        "prodCode/applyAssist" => {
            answers::whole_file(&server_path, &old, "pub fn unexpectedly_changed() {}\n")
        }
        _ => serde_json::Value::Null,
    })
    .await;
    for args in [
        vec!["assist", "src/lib.rs", "0", "8", "inline_fn"],
        vec!["assist", "src/lib.rs", "5", "0", "inline_fn"],
        vec!["assist", "src/lib.rs", "5", "8", "inline_fn", "--to", "0:8"],
        vec!["assist", "src/lib.rs", "5", "8", "inline_fn", "--to", "5:0"],
        vec!["assist", "src/lib.rs", "5", "8", "inline_fn", "--to", "4:8"],
        vec!["assist", "src/lib.rs", "5", "8", "inline_fn", "--to", "5:7"],
    ] {
        let output = run_cli(&ws, gw.addr, &args).await;
        assert!(!output.status.success(), "{args:?}: {}", stdout_of(&output));
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("one-based coordinate") || error.contains("selection end"),
            "{args:?}: {error}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    }
    assert_eq!(gw.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn lsp_rejects_malformed_editor_input_without_forwarding_it() {
    use tokio::io::AsyncWriteExt;
    for malformed in [
        b"Content-Length: 1\r\nContent-Length: 2\r\n\r\n{}".as_slice(),
        b"Content-Length: 2\r\n".as_slice(),
        b"Content-Length: 1\r\n\r\n\xff".as_slice(),
    ] {
        let ws = make_workspace();
        let home = tempfile::tempdir().expect("isolated home");
        let (addr, seen) = recording_gateway(|_| None, HashMap::new()).await;
        let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
            .args(["lsp", "--language", "go", "--remote", &addr.to_string()])
            .env("HOME", home.path())
            .env("XDG_CACHE_HOME", home.path().join(".cache"))
            .current_dir(ws.root())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("owned lsp child");
        let mut stdin = child.stdin.take().expect("stdin");
        let mut stdout = tokio::io::BufReader::new(child.stdout.take().expect("stdout"));
        let initialize = serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {}}
        })
        .to_string();
        stdin
            .write_all(
                format!("Content-Length: {}\r\n\r\n{initialize}", initialize.len()).as_bytes(),
            )
            .await
            .expect("initialize");
        read_lsp_message(&mut stdout).await;
        stdin.write_all(malformed).await.expect("malformed input");
        stdin.shutdown().await.expect("input EOF");
        drop(stdin);
        let output =
            tokio::time::timeout(std::time::Duration::from_secs(15), child.wait_with_output())
                .await
                .expect("malformed input retires the child")
                .expect("child output");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success(),
            "malformed input exited successfully: {malformed:?}"
        );
        assert!(stderr.contains("reading the editor's message"), "{stderr}");
        let log = seen.lock().expect("gateway log");
        let forwarded: Vec<_> = log
            .iter()
            .filter(|(_, event)| event.starts_with("lsp "))
            .map(|(_, event)| event.as_str())
            .collect();
        assert_eq!(
            forwarded,
            ["lsp initialize"],
            "malformed body reached the gateway"
        );
    }
}

#[tokio::test]
async fn lsp_syncs_only_the_decoded_top_level_save_method_before_forwarding() {
    use tokio::io::AsyncWriteExt;
    let ws = make_workspace();
    let home = tempfile::tempdir().expect("isolated home");
    let (addr, seen) = recording_gateway(
        |message| (message["method"] == "test/barrier").then_some(serde_json::json!(true)),
        HashMap::new(),
    )
    .await;
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args(["lsp", "--language", "go", "--remote", &addr.to_string()])
        .env("HOME", home.path())
        .env("XDG_CACHE_HOME", home.path().join(".cache"))
        .current_dir(ws.root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("owned bridge");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().expect("stdout"));
    let frame = |raw: &str| format!("Content-Length: {}\r\n\r\n{raw}", raw.len());
    stdin
        .write_all(
            frame(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}"#)
                .as_bytes(),
        )
        .await
        .expect("initialize");
    assert_eq!(read_lsp_message(&mut stdout).await["id"], 1);
    for (index, (raw, method, needs_sync)) in [
        (r#"{"params":{"method":"nested"},"method":"textDocument/didSave","jsonrpc":"2.0"}"#, "textDocument/didSave", true),
        (r#"{"jsonrpc":"2.0","meth\u006fd":"textDocument/did\u0053ave","params":{}}"#, "textDocument/didSave", true),
        (r#"{"params":{"method":"nested"},"method":"workspace/didChangeWatchedFiles","jsonrpc":"2.0"}"#, "workspace/didChangeWatchedFiles", true),
        (r#"{"params":{"method":"textDocument/didSave"},"method":"custom/notify","jsonrpc":"2.0"}"#, "custom/notify", false),
    ].into_iter().enumerate() {
        // No checkout files change, so the background file watcher cannot supply this sync.
        seen.lock().expect("log").clear();
        stdin.write_all(frame(raw).as_bytes()).await.expect("notification");
        let barrier = serde_json::json!({"jsonrpc":"2.0","id":index+2,"method":"test/barrier"}).to_string();
        stdin.write_all(frame(&barrier).as_bytes()).await.expect("barrier");
        assert_eq!(read_lsp_message(&mut stdout).await["id"], index+2);
        let log = seen.lock().expect("log").clone();
        let forwarded = log.iter().position(|(_, event)| event == &format!("lsp {method}")).expect("top-level method forwarded");
        let syncs: Vec<_> = log.iter().enumerate().filter(|(_, (_, event))| event.starts_with("sync ")).map(|(at, _)| at).collect();
        if needs_sync {
            assert_eq!(syncs.len(), 1, "one explicit sync must precede {method}: {log:?}");
            assert!(syncs[0] < forwarded, "sync landed after {method}: {log:?}");
        } else {
            assert!(syncs.is_empty(), "a nested save method triggered sync: {log:?}");
        }
    }
    drop(stdin);
    let status = tokio::time::timeout(std::time::Duration::from_secs(15), child.wait())
        .await
        .expect("bridge exits at EOF")
        .expect("wait bridge");
    assert!(status.success(), "{status}");
}

#[tokio::test]
async fn test_cli_resolve_smart_domain() {
    let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args(["resolve", "shop.code.internal", "--json"])
        .output()
        .await
        .expect("resolve output");
    assert!(out.status.success(), "resolve exited successfully");
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("parse json");
    assert_eq!(json["query"], "shop.code.internal");
    assert_eq!(json["is_internal"], true);
    assert_eq!(json["project"], "shop");
}

#[tokio::test]
async fn test_cli_resolve_srv_service() {
    let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args(["resolve", "_prod-code._tcp.code.internal"])
        .output()
        .await
        .expect("resolve srv output");
    assert!(out.status.success(), "resolve srv exited successfully");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Internal cluster domain") || text.contains("Type:"));
}

#[tokio::test]
async fn test_cli_prod_code_cluster_env_defaults_to_auto() {
    let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args(["resolve", "cluster.code.internal", "--json"])
        .env("PROD_CODE_CLUSTER", "10G")
        .env_remove("PROD_CODE_REMOTE")
        .output()
        .await
        .expect("resolve with cluster env");
    assert!(out.status.success());
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("parse json");
    assert_eq!(json["is_internal"], true);
}

#[tokio::test]
async fn cli_supports_repeatable_symbol_flag_for_batch_queries() {
    let ws = make_workspace();
    let path = ws.path("src/lib.rs");
    let p = path.clone();

    let gw = MockGateway::start(move |method, params| match method {
        "workspace/symbol" => {
            let q = params
                .pointer("/query")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            match q {
                "Order" => serde_json::json!([answers::symbol("Order", 23, &p, 1, 12)]),
                "calculate" => serde_json::json!([answers::symbol("calculate", 12, &p, 5, 8)]),
                _ => serde_json::json!([]),
            }
        }
        "textDocument/definition" => {
            let line = params
                .pointer("/position/line")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32
                + 1;
            let col = if line == 1 { 12 } else { 8 };
            answers::locations(&p, &[(line, col)])
        }
        _ => serde_json::Value::Null,
    })
    .await;

    let out = run_cli(
        &ws,
        gw.addr,
        &[
            "def",
            "--symbol",
            "Order",
            "--symbol",
            "calculate",
            "--symbol",
            "MissingSym",
        ],
    )
    .await;
    assert!(out.status.success(), "{}", stderr_of(&out));
    let stdout = stdout_of(&out);
    assert!(stdout.contains("=== [1/3] Order ==="), "{stdout}");
    assert!(stdout.contains("pub struct Order"), "{stdout}");
    assert!(stdout.contains("=== [2/3] calculate ==="), "{stdout}");
    assert!(stdout.contains("pub fn calculate() -> i32"), "{stdout}");
    assert!(stdout.contains("=== [3/3] MissingSym ==="), "{stdout}");
    assert!(
        stdout.contains("Error: no symbol named `MissingSym`"),
        "{stdout}"
    );
}
