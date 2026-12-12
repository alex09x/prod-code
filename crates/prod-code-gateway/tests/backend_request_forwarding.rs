/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

#[path = "backend_request_forwarding/harness.rs"]
mod harness;

use futures_util::{SinkExt, StreamExt};
use harness::{Gateway, WATCHDOG, has_reply, wait_for_log};
use prod_code_protocol::{HandshakeRequest, PROTOCOL_VERSION, ProdCodeCodec, WireMessage};
use std::path::Path;
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_util::codec::Framed;

/// The gateway probes whether it can run shadow hypotheses as overlay mounts. That probe takes
/// about a second on an idle node and several on a loaded one, and used to run before the
/// listener bound, so a loaded node looked like a gateway that never announced its address.
/// A stand-in `unshare` that hangs makes the probe's duration deterministic.
#[cfg(target_os = "linux")]
#[test]
fn the_gateway_announces_its_address_while_the_overlay_probe_is_still_running() {
    use std::os::unix::fs::PermissionsExt;
    let tools = tempfile::tempdir().expect("stand-in tools");
    let unshare = tools.path().join("unshare");
    std::fs::write(&unshare, "#!/bin/sh\nexec sleep 40\n").expect("stand-in unshare");
    std::fs::set_permissions(&unshare, std::fs::Permissions::from_mode(0o755))
        .expect("stand-in is executable");
    let log_dir = tempfile::tempdir().expect("fake log directory");
    let begun = std::time::Instant::now();
    let _gateway =
        Gateway::start_with_path(&log_dir.path().join("gopls.jsonl"), Some(tools.path()));
    assert!(
        begun.elapsed() < std::time::Duration::from_secs(20),
        "the gateway waited for the overlay probe before it announced its address: {:?}",
        begun.elapsed()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn fallback_auto_replies_do_not_cross_the_session_boundary() {
    let log_dir = tempfile::tempdir().expect("fake log directory");
    let log = log_dir.path().join("gopls.jsonl");
    let gateway = Gateway::start(&log);
    let client_root = tempfile::tempdir().expect("client workspace");
    std::fs::write(
        client_root.path().join("go.mod"),
        "module example.com/fallback\n\ngo 1.22\n",
    )
    .expect("go module");

    timeout(WATCHDOG, exchange(&gateway, &client_root, &log))
        .await
        .expect("fallback exchange finishes within its watchdog");
}

/// The Go fallback answers a diagnostic pull the way the managed engine does: gopls's empty
/// `kind` on a complete report becomes `full`; an incomplete report, an error, an unchanged
/// report and another method's look-alike reach the client as gopls sent them (#1448).
#[tokio::test(flavor = "current_thread")]
async fn fallback_go_diagnostic_reports_are_normalized_like_the_managed_engine() {
    let log_dir = tempfile::tempdir().expect("fake log directory");
    let gateway = Gateway::start(&log_dir.path().join("gopls.jsonl"));
    let client_root = tempfile::tempdir().expect("client workspace");
    std::fs::write(
        client_root.path().join("go.mod"),
        "module example.com/fallback\n\ngo 1.22\n",
    )
    .expect("go module");
    let mut framed = timeout(WATCHDOG, session(&gateway, &client_root))
        .await
        .expect("fallback session starts");
    let cases = [
        (801, "textDocument/diagnostic", "complete"),
        (802, "textDocument/diagnostic", "no-items"),
        (803, "textDocument/diagnostic", "error"),
        (804, "textDocument/diagnostic", "unchanged"),
        (805, "textDocument/hover", "complete"),
    ];
    for (id, method, case) in cases {
        let request = serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method,
            "params": {"case": case}});
        framed
            .send(WireMessage::LspPayload(request.to_string()))
            .await
            .expect("request reaches fallback");
    }
    let mut kinds = std::collections::BTreeMap::new();
    timeout(WATCHDOG, async {
        while kinds.len() < cases.len() {
            let Some(Ok(WireMessage::LspPayload(payload))) = framed.next().await else {
                panic!("gateway closed while forwarding fallback answers");
            };
            let value: serde_json::Value = serde_json::from_str(&payload).expect("JSON answer");
            if let Some(id) = value.get("id").and_then(serde_json::Value::as_u64)
                && (801..=805).contains(&id)
            {
                let kind = value.pointer("/result/kind").cloned();
                kinds.insert(id, (kind, value.get("error").is_some()));
            }
        }
    })
    .await
    .expect("every answer arrives");
    let kind = |k: &str| (Some(serde_json::json!(k)), false);
    assert_eq!(kinds[&801], kind("full"), "complete empty-kind report");
    assert_eq!(kinds[&802], kind(""), "a report without items stays strict");
    assert_eq!(kinds[&803], (None, true), "an error stays an error");
    assert_eq!(kinds[&804], kind("unchanged"));
    assert_eq!(kinds[&805], kind(""), "only diagnostic answers are touched");
}

async fn session(
    gateway: &Gateway,
    client_root: &tempfile::TempDir,
) -> Framed<TcpStream, ProdCodeCodec> {
    let stream = TcpStream::connect(gateway.addr)
        .await
        .expect("gateway connection");
    let mut framed = Framed::new(stream, ProdCodeCodec::new());
    framed
        .send(WireMessage::HandshakeRequest(HandshakeRequest {
            protocol_version: PROTOCOL_VERSION,
            supported_versions: None,
            capabilities: None,
            client_name: "fallback-forwarding-test".to_string(),
            client_pid: std::process::id(),
            auth_token: None,
            client_workspace_root: client_root.path().display().to_string(),
            preferred_engine: Some("go".to_string()),
            base_workspace_name: None,
            engine_subpath: None,
            client_agent: None,
            client_host: None,
            purpose: None,
            redirect_count: 0,
            refused_by: Vec::new(),
        }))
        .await
        .expect("handshake is sent");
    let Some(Ok(WireMessage::HandshakeResponse(response))) = framed.next().await else {
        panic!("fallback session was not initialized");
    };
    assert_eq!(response.detected_engine, "go");
    framed
}

async fn exchange(gateway: &Gateway, client_root: &tempfile::TempDir, log: &Path) {
    let mut framed = session(gateway, client_root).await;
    framed
        .send(WireMessage::LspPayload(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 700,
                "method": "test/trigger",
                "params": {}
            })
            .to_string(),
        ))
        .await
        .expect("trigger reaches fallback");

    let mut payloads = Vec::new();
    let mut saw_response = false;
    let mut saw_unknown = false;
    let mut saw_notification = false;
    let mut saw_missing_id = false;
    let mut saw_null_id = false;
    let mut saw_malformed = false;
    let delivered = timeout(WATCHDOG, async {
        while !(saw_response
            && saw_unknown
            && saw_notification
            && saw_missing_id
            && saw_null_id
            && saw_malformed)
        {
            let Some(Ok(WireMessage::LspPayload(payload))) = framed.next().await else {
                panic!("gateway closed while forwarding fallback frames");
            };
            saw_malformed |= payload == MALFORMED_NOTIFICATION;
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&payload) {
                saw_response |= value.get("id") == Some(&serde_json::json!(700))
                    && value
                        .pointer("/result/from")
                        .and_then(serde_json::Value::as_str)
                        == Some("fake");
                saw_unknown |= value.get("id") == Some(&serde_json::json!("unknown"))
                    && value.get("method").and_then(serde_json::Value::as_str)
                        == Some("workspace/unknown");
                saw_notification |= value.get("method").and_then(serde_json::Value::as_str)
                    == Some("window/logMessage");
                saw_missing_id |= value.get("method").and_then(serde_json::Value::as_str)
                    == Some("window/workDoneProgress/create")
                    && value.get("id").is_none();
                saw_null_id |= value.get("method").and_then(serde_json::Value::as_str)
                    == Some("client/registerCapability")
                    && value.get("id") == Some(&serde_json::Value::Null);
                payloads.push(value);
            }
        }
    })
    .await;
    assert!(
        delivered.is_ok(),
        "only deliverable fallback frames arrive before watchdog: {payloads:?}"
    );

    assert!(
        !payloads.iter().any(|value| {
            value.get("method").and_then(serde_json::Value::as_str)
                == Some("window/workDoneProgress/create")
                && value.get("id") == Some(&serde_json::json!(700))
        }),
        "the auto-answered request sharing the client request ID was forwarded"
    );
    assert!(
        !payloads.iter().any(|value| {
            value.get("method").and_then(serde_json::Value::as_str)
                == Some("client/registerCapability")
                && value.get("id") == Some(&serde_json::json!("capability"))
        }),
        "client/registerCapability was forwarded after the fallback answered it"
    );
    assert!(
        !payloads.iter().any(|value| {
            value.get("method").and_then(serde_json::Value::as_str)
                == Some("workspace/configuration")
                && value.get("id") == Some(&serde_json::json!(19))
        }),
        "workspace/configuration was forwarded after the fallback answered it"
    );

    framed
        .send(WireMessage::LspPayload(
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": "unknown",
                "result": {"accepted": true}
            })
            .to_string(),
        ))
        .await
        .expect("unknown request response reaches fallback");

    wait_for_log(log, |entries| {
        has_reply(entries, serde_json::json!(700), serde_json::Value::Null)
            && has_reply(
                entries,
                serde_json::json!("capability"),
                serde_json::Value::Null,
            )
            && has_reply(entries, serde_json::json!(19), serde_json::json!([{}]))
            && has_reply(entries, serde_json::Value::Null, serde_json::Value::Null)
            && entries.iter().any(|entry| {
                entry.get("id") == Some(&serde_json::json!("unknown"))
                    && entry.pointer("/result/accepted") == Some(&serde_json::Value::Bool(true))
            })
    })
    .await;

    framed
        .send(WireMessage::Disconnect {
            reason: "test complete".to_string(),
        })
        .await
        .expect("session disconnect");
}

const MALFORMED_NOTIFICATION: &str = r#"{"jsonrpc":"2.0","method":"window/logMessage","params":"#;
