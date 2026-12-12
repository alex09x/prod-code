/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! #2166: several `code_definition` calls of one client, each asking by symbol name only, in a
//! TypeScript checkout. Each call asks the server two questions (`workspace/symbol`, then
//! `textDocument/definition`) and they finished one after another in the checkout's one pooled
//! session. Now each takes a session of its own, up to a limit; other languages keep one.

use futures_util::{SinkExt, StreamExt};
use prod_code_mcp::protocol::{McpContentItem, McpToolCallResult};
use prod_code_mcp::session::MAX_SESSIONS_PER_CHECKOUT;
use prod_code_mcp::tools::execute_tool;
use prod_code_protocol::{
    HandshakeResponse, PROTOCOL_VERSION, ProdCodeCodec, SyncProbeResponse, SyncResponse,
    WireMessage,
};
use prod_code_testkit::{Workspace, answers};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::codec::Framed;

/// What the fake server takes to answer `workspace/symbol` and `textDocument/definition`.
const DELAY: Duration = Duration::from_millis(400);

/// What the fake gateway saw: the requests it was asked, and which sessions asked them.
#[derive(Default)]
struct Seen {
    symbol: AtomicUsize,
    definition: AtomicUsize,
    next_session: AtomicU64,
    /// The sessions that sent at least one LSP request.
    asking: Mutex<HashSet<u64>>,
}

/// A gateway of one engine whose server answers a symbol search and a definition after a delay,
/// each connection in a task of its own and without holding up a runtime thread meanwhile.
struct Fake {
    addr: SocketAddr,
    seen: Arc<Seen>,
    delay_ms: Arc<AtomicU64>,
}

impl Fake {
    async fn start(engine: &'static str, file: &Path, line: u32, col: u32) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("gateway address");
        let seen = Arc::new(Seen::default());
        let delay_ms = Arc::new(AtomicU64::new(DELAY.as_millis() as u64));
        let canned = (
            serde_json::json!([answers::symbol("target", 12, file, line, col)]),
            answers::locations(file, &[(line, col)]),
        );
        let (served, delay) = (Arc::clone(&seen), Arc::clone(&delay_ms));
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let session = served.next_session.fetch_add(1, Ordering::SeqCst);
                let (served, delay, canned) =
                    (Arc::clone(&served), Arc::clone(&delay), canned.clone());
                tokio::spawn(async move {
                    let _ = serve(socket, engine, session, served, delay, canned).await;
                });
            }
        });
        Self {
            addr,
            seen,
            delay_ms,
        }
    }

    fn counts(&self) -> (usize, usize) {
        (
            self.seen.symbol.load(Ordering::SeqCst),
            self.seen.definition.load(Ordering::SeqCst),
        )
    }

    fn sessions_asking(&self) -> usize {
        self.seen.asking.lock().unwrap().len()
    }
}

async fn serve(
    socket: TcpStream,
    engine: &'static str,
    session: u64,
    seen: Arc<Seen>,
    delay_ms: Arc<AtomicU64>,
    (symbols, definition): (serde_json::Value, serde_json::Value),
) -> anyhow::Result<()> {
    let mut framed = Framed::new(socket, ProdCodeCodec::new());
    while let Some(message) = framed.next().await {
        match message? {
            WireMessage::SyncProbeRequest(request) => {
                let missing = request.files.iter().map(|f| f.relative_path.clone());
                framed
                    .send(WireMessage::SyncProbeResponse(SyncProbeResponse {
                        server_workspace_root: request.client_workspace_root,
                        seeded: false,
                        files_deleted: 0,
                        missing: missing.collect(),
                    }))
                    .await?;
            }
            WireMessage::SyncRequest(request) => {
                framed
                    .send(WireMessage::SyncResponse(SyncResponse {
                        server_workspace_root: request.client_workspace_root,
                        files_updated: request.files.len(),
                        files_deleted: 0,
                        bytes_transferred: 0,
                        duration_ms: 1,
                        workspace_was_fresh: false,
                        stale_paths: Vec::new(),
                    }))
                    .await?;
            }
            WireMessage::HandshakeRequest(request) => {
                framed
                    .send(WireMessage::HandshakeResponse(HandshakeResponse {
                        protocol_version: PROTOCOL_VERSION,
                        server_pid: std::process::id(),
                        session_id: session,
                        server_workspace_root: request.client_workspace_root,
                        detected_engine: engine.to_string(),
                        stale_paths: Vec::new(),
                        engine_age_ms: None,
                        index_gated: false,
                        capabilities: None,
                    }))
                    .await?;
            }
            WireMessage::LspPayload(payload) => {
                let Ok(request) = serde_json::from_str::<serde_json::Value>(&payload) else {
                    continue;
                };
                let Some(id) = request.get("id").cloned() else {
                    continue;
                };
                seen.asking.lock().unwrap().insert(session);
                let delay = Duration::from_millis(delay_ms.load(Ordering::SeqCst));
                let result = match request["method"].as_str().unwrap_or("") {
                    "initialize" => serde_json::json!({ "capabilities": {
                        "workspaceSymbolProvider": true, "definitionProvider": true
                    }}),
                    "workspace/symbol" => {
                        seen.symbol.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(delay).await;
                        symbols.clone()
                    }
                    "textDocument/definition" => {
                        seen.definition.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(delay).await;
                        definition.clone()
                    }
                    _ => serde_json::Value::Null,
                };
                let reply = serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": result });
                framed
                    .send(WireMessage::LspPayload(reply.to_string()))
                    .await?;
            }
            WireMessage::Disconnect { .. } => break,
            _ => {}
        }
    }
    Ok(())
}

fn typescript_workspace() -> Workspace {
    Workspace::new(&[
        (
            "package.json",
            "{\"name\":\"fixture\",\"version\":\"0.1.0\"}\n",
        ),
        (
            "tsconfig.json",
            "{\"compilerOptions\":{\"strict\":true},\"include\":[\"src\"]}\n",
        ),
        (
            "src/target.ts",
            "export function target(): number {\n  return 1;\n}\n",
        ),
    ])
}

fn text_of(result: &McpToolCallResult) -> String {
    result
        .content
        .iter()
        .map(|McpContentItem::Text { text }| text.clone())
        .collect::<Vec<_>>()
        .join("\n")
}

/// One `code_definition` call that gives only the symbol, and how long it took.
fn ask(
    remote: SocketAddr,
    root: PathBuf,
    arguments: serde_json::Value,
) -> tokio::task::JoinHandle<(Duration, anyhow::Result<McpToolCallResult>)> {
    tokio::spawn(async move {
        let started = Instant::now();
        let result = execute_tool(remote, &root, "code_definition", arguments).await;
        (started.elapsed(), result)
    })
}

fn by_symbol() -> serde_json::Value {
    serde_json::json!({ "symbol": "target", "body": false })
}

/// Runs `calls` at once against `gateway` and checks each answers with the fixture's position.
async fn answers_of(
    gateway: &Fake,
    ws: &Workspace,
    calls: usize,
    position: String,
) -> (Duration, Vec<Duration>) {
    let started = Instant::now();
    let tasks: Vec<_> = (0..calls)
        .map(|_| ask(gateway.addr, ws.root(), by_symbol()))
        .collect();
    let mut each = Vec::new();
    for task in tasks {
        let (took, result) = task.await.expect("the call ran");
        let result = result.expect("the call answered");
        let text = text_of(&result);
        assert!(!result.is_error, "{text}");
        assert!(text.contains(&position), "{text}");
        each.push(took);
    }
    (started.elapsed(), each)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_definitions_in_a_typescript_checkout_run_in_parallel_sessions() {
    let calls = MAX_SESSIONS_PER_CHECKOUT;
    assert!((4..=8).contains(&calls), "the limit is between 4 and 8");
    let ws = typescript_workspace();
    let file = ws.path("src/target.ts");
    let gateway = Fake::start("typescript", &file, 1, 17).await;
    let position = format!("{}:1:17", file.display());

    // One call first, so the checkout's pooled session is open and warm.
    let (_, warm) = answers_of(&gateway, &ws, 1, position.clone()).await;
    let (symbols, definitions) = gateway.counts();
    println!("warm-up call: {warm:?}");

    let (total, each) = answers_of(&gateway, &ws, calls, position).await;
    println!("{calls} concurrent calls, {DELAY:?} for each answer: total {total:?}, each {each:?}");
    let (symbols_now, definitions_now) = gateway.counts();
    assert_eq!(symbols_now - symbols, calls, "workspace/symbol requests");
    assert_eq!(
        definitions_now - definitions,
        calls,
        "textDocument/definition requests"
    );

    // One after another they would take `calls` x 2 x DELAY; run in parallel, about 2 x DELAY.
    let serial = DELAY * (calls as u32) * 2;
    assert!(total < serial / 2, "the batch took {total:?} of {serial:?}");
    for took in &each {
        assert!(*took < serial / 2, "a call took {took:?} of {serial:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_above_the_session_limit_is_told_it_is_queued() {
    let ws = typescript_workspace();
    let file = ws.path("src/target.ts");
    let gateway = Fake::start("typescript", &file, 1, 17).await;
    // The answers take so long that every session the checkout may have stays in use.
    gateway.delay_ms.store(60_000, Ordering::SeqCst);
    let held: Vec<_> = (0..MAX_SESSIONS_PER_CHECKOUT)
        .map(|_| ask(gateway.addr, ws.root(), by_symbol()))
        .collect();
    let waiting_since = Instant::now();
    while gateway.counts().0 < MAX_SESSIONS_PER_CHECKOUT {
        assert!(
            waiting_since.elapsed() < Duration::from_secs(20),
            "only {} of {MAX_SESSIONS_PER_CHECKOUT} calls reached the server",
            gateway.counts().0
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let started = Instant::now();
    let result = execute_tool(
        gateway.addr,
        &ws.root(),
        "code_definition",
        serde_json::json!({ "symbol": "target", "body": false, "budget_ms": 300 }),
    )
    .await;
    let elapsed = started.elapsed();
    let (is_error, text) = match result {
        Ok(result) => (result.is_error, text_of(&result)),
        Err(error) => (true, format!("{error:#}")),
    };
    for call in held {
        call.abort();
    }
    println!("the call above the limit returned after {elapsed:?}: {text}");
    assert!(is_error, "{text}");
    assert!(text.contains("still queued"), "{text}");
    assert!(
        text.contains("waiting for another query in this workspace"),
        "{text}"
    );
    assert!(elapsed < Duration::from_millis(1_200), "{elapsed:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_definitions_in_a_rust_checkout_share_one_session() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("src/lib.rs", "pub fn target() {}\n"),
    ]);
    let file = ws.path("src/lib.rs");
    let gateway = Fake::start("rust", &file, 1, 8).await;
    gateway.delay_ms.store(100, Ordering::SeqCst);

    let calls = MAX_SESSIONS_PER_CHECKOUT;
    let position = format!("{}:1:8", file.display());
    let (total, each) = answers_of(&gateway, &ws, calls, position).await;
    println!("{calls} concurrent calls in a Rust checkout: total {total:?}, each {each:?}");
    let (symbols, definitions) = gateway.counts();
    assert_eq!((symbols, definitions), (calls, calls));
    assert_eq!(
        gateway.sessions_asking(),
        1,
        "every call went through the one pooled session"
    );
}
