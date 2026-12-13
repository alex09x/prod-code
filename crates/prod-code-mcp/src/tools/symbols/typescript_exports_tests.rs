/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `code_symbols` by name for exported TypeScript functions against a server that has opened no
//! file yet and answers every `workspace/symbol` and `documentSymbol` empty (#2188).

use crate::protocol::McpContentItem;
use crate::tools::execute_tool;
use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{
    HandshakeResponse, PROTOCOL_VERSION, ProdCodeCodec, SyncProbeResponse, SyncResponse,
    WireMessage,
};
use prod_code_testkit::Workspace;
use tokio::net::{TcpListener, TcpStream};
use tokio_util::codec::Framed;

async fn gateway() -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let _ = serve(socket).await;
            });
        }
    });
    address
}

async fn serve(socket: TcpStream) -> anyhow::Result<()> {
    let mut framed = Framed::new(socket, ProdCodeCodec::new());
    while let Some(message) = framed.next().await {
        match message? {
            WireMessage::SyncProbeRequest(request) => {
                let missing = request.files.iter().map(|f| f.relative_path.clone());
                framed
                    .send(WireMessage::SyncProbeResponse(SyncProbeResponse {
                        server_workspace_root: request.client_workspace_root.clone(),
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
                        session_id: 1,
                        server_workspace_root: request.client_workspace_root,
                        detected_engine: "typescript".to_string(),
                        stale_paths: Vec::new(),
                        engine_age_ms: None,
                        index_gated: false,
                        capabilities: None,
                    }))
                    .await?;
            }
            WireMessage::LspPayload(payload) => {
                let request: serde_json::Value = serde_json::from_str(&payload)?;
                let Some(id) = request.get("id").cloned() else {
                    continue;
                };
                let result = match request.get("method").and_then(|value| value.as_str()) {
                    Some("initialize") => serde_json::json!({
                        "capabilities": { "workspaceSymbolProvider": true }
                    }),
                    Some("workspace/symbol" | "textDocument/documentSymbol") => {
                        serde_json::json!([])
                    }
                    _ => serde_json::Value::Null,
                };
                framed
                    .send(WireMessage::LspPayload(
                        serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": result })
                            .to_string(),
                    ))
                    .await?;
            }
            WireMessage::Disconnect { .. } => break,
            _ => {}
        }
    }
    Ok(())
}

async fn symbols(ws: &Workspace, name: &str) -> String {
    let addr = gateway().await;
    let result = execute_tool(
        addr,
        &ws.root(),
        "code_symbols",
        serde_json::json!({ "query": name }),
    )
    .await
    .unwrap();
    let McpContentItem::Text { text } = &result.content[0];
    text.clone()
}

fn workspace() -> Workspace {
    Workspace::new(&[
        ("package.json", "{ \"name\": \"demo\" }\n"),
        ("tsconfig.json", "{ \"compilerOptions\": {} }\n"),
        (
            "src/lanes.ts",
            "export function updateLanes(x: number) { return x; }\n\
             export async function fetchLanes() { return []; }\n\
             export default function drawBoard() {}\n\
             export const makeLane = () => 1;\n",
        ),
        (
            "src/more/lanes.mts",
            "export function updateLanes(x: number) { return x; }\n\
             export async function fetchLanes() { return []; }\n\
             export default function drawBoard() {}\n\
             export const makeLane = () => 1;\n",
        ),
        (
            "src/ghost.ts",
            "// export function ghostFn() {}\n\
             const s = \"export function ghostFn()\";\n\
             ghostFn();\n",
        ),
    ])
}

/// An empty `workspace/symbol` answer on a TypeScript checkout used to end the search with no
/// declaration, whatever form the exported function took, once the name was declared twice (a
/// sole declaration is read from the source while the server still loads).
#[tokio::test]
async fn exported_typescript_functions_are_found_when_the_server_answers_empty() {
    let ws = workspace();
    for (name, spot) in [
        ("updateLanes", "src/lanes.ts:1:17"),
        ("fetchLanes", "src/lanes.ts:2:23"),
        ("drawBoard", "src/lanes.ts:3:25"),
        ("makeLane", "src/lanes.ts:4:14"),
    ] {
        let text = symbols(&ws, name).await;
        // A match of the search itself, not the sentence that only mentions an unlisted one.
        assert!(!text.contains("No symbols match"), "{name}: {text}");
        assert!(!text.contains("is declared at"), "{name}: {text}");
        assert!(text.contains(spot), "{name}: {text}");
        let twin = spot.replace("src/lanes.ts", "src/more/lanes.mts");
        assert!(text.contains(&twin), "{name} in the second file: {text}");
    }
}

/// A name that only a comment, a string literal or a call site mentions is no declaration.
#[tokio::test]
async fn a_comment_a_string_and_a_call_site_declare_nothing_in_typescript() {
    let ws = workspace();
    let text = symbols(&ws, "ghostFn").await;
    assert!(!text.contains("src/ghost.ts:"), "{text}");
}
