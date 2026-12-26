/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{AnyStream, ProdCodeCodec, WireMessage};
use std::collections::HashMap;
use std::path::PathBuf;
use tokio_util::codec::Framed;

use super::super::pool::is_connection_error;
use super::super::types::{LspSession, budget_for};

/// Connects a session directly to a framed peer that replies once, without the testkit's
/// normal result wrapper. This keeps malformed JSON-RPC envelopes observable at the
/// session boundary.
async fn raw_session(reply: serde_json::Value) -> LspSession {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut peer = Framed::new(socket, ProdCodeCodec::new());
        let request = match peer.next().await {
            Some(Ok(WireMessage::LspPayload(json))) => {
                serde_json::from_str::<serde_json::Value>(&json).unwrap()
            }
            other => panic!("expected an LSP request, got {other:?}"),
        };
        let mut reply = reply;
        reply["jsonrpc"] = serde_json::json!("2.0");
        reply["id"] = request["id"].clone();
        peer.send(WireMessage::LspPayload(reply.to_string()))
            .await
            .unwrap();
    });
    LspSession {
        remote: addr,
        framed: Framed::new(
            AnyStream::connect(addr).await.unwrap(),
            ProdCodeCodec::new(),
        ),
        root: PathBuf::new(),
        opened: HashMap::new(),
        next_id: 1,
        engine: "test".to_string(),
        engine_loaded: None,
        refreshed: None,
        index_gated: false,
        goes_by_text: false,
        follows_moves: false,
    }
}

async fn raw_session_disconnect(reason: &'static str) -> LspSession {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut peer = Framed::new(socket, ProdCodeCodec::new());
        assert!(matches!(
            peer.next().await.unwrap().unwrap(),
            WireMessage::LspPayload(_)
        ));
        peer.send(WireMessage::Disconnect {
            reason: reason.to_string(),
        })
        .await
        .unwrap();
    });
    LspSession {
        remote: addr,
        framed: Framed::new(
            AnyStream::connect(addr).await.unwrap(),
            ProdCodeCodec::new(),
        ),
        root: PathBuf::new(),
        opened: HashMap::new(),
        next_id: 1,
        engine: "test".to_string(),
        engine_loaded: None,
        refreshed: None,
        index_gated: false,
        goes_by_text: false,
        follows_moves: false,
    }
}

#[tokio::test]
async fn a_missing_result_is_an_actionable_method_error() {
    let mut session = raw_session(serde_json::json!({})).await;
    let error = session
        .request("textDocument/implementation", serde_json::json!({}))
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(error, "textDocument/implementation response has no result");
}

#[tokio::test]
async fn explicit_null_and_ordinary_results_are_preserved() {
    for expected in [
        serde_json::Value::Null,
        serde_json::json!([]),
        serde_json::json!({ "found": true }),
        serde_json::json!(7),
    ] {
        let mut session = raw_session(serde_json::json!({ "result": expected.clone() })).await;
        assert_eq!(
            session
                .request("textDocument/implementation", serde_json::json!({}))
                .await
                .unwrap(),
            expected
        );
    }
}

#[tokio::test]
async fn an_error_envelope_remains_an_error() {
    let mut session = raw_session(serde_json::json!({
        "error": { "code": -32001, "message": "server refused" }
    }))
    .await;
    let error = session
        .request("textDocument/implementation", serde_json::json!({}))
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(error, "textDocument/implementation failed: server refused");
}

#[tokio::test]
async fn a_gateway_disconnect_is_a_retryable_connection_error() {
    let mut session =
        raw_session_disconnect(prod_code_protocol::WORKSPACE_MODEL_CHANGED_REASON).await;
    let error = session
        .request("textDocument/documentSymbol", serde_json::json!({}))
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "gateway closed the session: {}",
            prod_code_protocol::WORKSPACE_MODEL_CHANGED_REASON
        )
    );
    assert!(is_connection_error(&error));
}

#[test]
fn a_full_check_gets_more_time_than_an_interactive_query() {
    assert_eq!(budget_for("textDocument/hover").as_secs(), 60);
    assert_eq!(budget_for("textDocument/diagnostic").as_secs(), 300);
    assert_eq!(budget_for("prodCode/structuralReplace").as_secs(), 900);
}

/// What a server that does not report its indexing could not say about an empty answer on the way
/// is dropped once the tool has an answer; what a server that reported work said stays (#1969).
#[test]
fn only_the_notes_of_reported_work_are_kept_once_a_tool_has_its_answer() {
    use super::super::types::{record_indexing_note, retain_busy_indexing_notes};
    use prod_code_protocol::readiness::{Busy, NotIndexed};

    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    record_indexing_note(&root, &Busy::unreported(2000));
    record_indexing_note(
        &root,
        &Busy {
            title: "indexing".into(),
            message: None,
            percentage: Some(25),
            for_ms: 3000,
            unreported: false,
            not_indexed: None,
            early: None,
        },
    );
    retain_busy_indexing_notes(&root);
    let kept = super::super::types::take_indexing_notes(&root);
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(kept[0].is_busy());
    assert_eq!(kept[0].retry_after_secs, Some(9));

    // Targets the index lacks may hold more uses than the answer lists, empty or not (#2411).
    record_indexing_note(
        &root,
        &Busy::not_indexed(NotIndexed {
            targets: "`b` of b".to_string(),
            mendable: true,
            left: None,
        }),
    );
    retain_busy_indexing_notes(&root);
    let kept = super::super::types::take_indexing_notes(&root);
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(kept[0].not_indexed.is_some() && !kept[0].is_busy());

    // A change that an answer did not wait for is named under it, once for several questions.
    let mut early = Busy::unreported(3000);
    early.unreported = false;
    early.early = Some("src/a.rs changed".to_string());
    record_indexing_note(&root, &early);
    record_indexing_note(&root, &early);
    retain_busy_indexing_notes(&root);
    let kept = super::super::types::take_indexing_notes(&root);
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(kept[0].early && !kept[0].is_busy(), "{kept:?}");
    assert_eq!(kept[0].text, "src/a.rs changed");

    // Uses in a target without an index can be missing from such an answer as well.
    early.not_indexed = Some(prod_code_protocol::readiness::NotIndexed {
        targets: "`b` of b".to_string(),
        ..Default::default()
    });
    record_indexing_note(&root, &early);
    let both = super::super::types::take_indexing_notes(&root);
    let told: Vec<_> = both
        .iter()
        .map(|note| (note.early, note.not_indexed.is_some()))
        .collect();
    assert_eq!(told, [(true, false), (false, true)]);

    // Nothing recorded, or only the silent kind: nothing is left, and nothing fails.
    retain_busy_indexing_notes(&root);
    record_indexing_note(&root, &Busy::unreported(1000));
    retain_busy_indexing_notes(&root);
    assert!(super::super::types::take_indexing_notes(&root).is_empty());
}

#[test]
fn rebalance_error_is_classified_as_connection_error() {
    let err = anyhow::anyhow!("session rebalanced to 127.0.0.1:9400: congested gateway");
    assert!(is_connection_error(&err));
}
