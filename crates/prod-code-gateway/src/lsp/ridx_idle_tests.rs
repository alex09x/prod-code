/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A sibling worktree's ridx root that is indexed=false, building=false and has no error: the
//! first semantic call starts its index instead of waiting for a build nobody queued.

use super::test_support::ridx_server_answering;
use prod_code_engine_generic::{GenericLspConfig, GenericLspEngine};
use serde_json::{Value, json};
use std::time::Duration;

fn declaring_ridx() -> Value {
    json!({"result": {"capabilities": {"experimental": {"ridx": {
        "requestOptions": {"minVersion": 1},
        "methods": {"ridx/status": 2, "ridx/safeDelete": 2, "textDocument/diagnostic": 1}
    }}}}})
}

fn status(root: &str, state: Value) -> Value {
    let mut entry = json!({"root": root});
    entry
        .as_object_mut()
        .unwrap()
        .extend(state.as_object().unwrap().clone());
    json!({"result": {"roots": [entry]}})
}

/// A started engine whose server reports `before` for its root until it is told of a changed
/// workspace folder, and `after` from then on.
async fn engine(dir: &tempfile::TempDir, before: Value, after: Value) -> GenericLspEngine {
    let root = dir.path().to_string_lossy().into_owned();
    let answers = json!({
        "initialize": declaring_ridx(),
        "ridx/status": status(&root, before),
        "ridx/status@started": status(&root, after),
        "textDocument/definition": {"result": [{"uri": "file:///w/a.rs"}]},
    });
    let settings = GenericLspConfig {
        index_wait: Duration::from_millis(1500),
        ..Default::default()
    };
    let engine = ridx_server_answering(dir.path(), answers, settings).await;
    engine.initialize().await.unwrap();
    engine
}

async fn folder_events(engine: &GenericLspEngine) -> Vec<Value> {
    let events = engine.send_request("test/events", json!({})).await.unwrap();
    events["result"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["method"] == "workspace/didChangeWorkspaceFolders")
        .cloned()
        .collect()
}

async fn definition(engine: &GenericLspEngine) -> anyhow::Result<Value> {
    let params = json!({"textDocument": {"uri": "file:///w/a.rs"},
                        "position": {"line": 0, "character": 0}});
    engine.send_request("textDocument/definition", params).await
}

const IDLE: &str = r#"{"indexed": false, "building": false, "error": null}"#;

fn state(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

/// An idle unbuilt root gets its build started by the first navigation call, which then
/// answers once the server reports the root indexed; a later call starts nothing more.
#[cfg(unix)]
#[tokio::test]
async fn the_first_semantic_call_starts_the_index_of_an_idle_unbuilt_root() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(
        &dir,
        state(IDLE),
        state(r#"{"indexed": true, "building": false}"#),
    )
    .await;
    definition(&engine).await.unwrap();
    let events = folder_events(&engine).await;
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(events[0]["params"]["event"]["added"], json!([]));
    assert_eq!(events[1]["params"]["event"]["removed"], json!([]));
    let root = &events[1]["params"]["event"]["added"][0];
    assert!(
        root["uri"].as_str().unwrap().starts_with("file://"),
        "{root}"
    );
    definition(&engine).await.unwrap();
    assert_eq!(folder_events(&engine).await.len(), 2);
}

/// A root that is already building, indexed or failed is not restarted.
#[cfg(unix)]
#[tokio::test]
async fn a_root_building_indexed_or_failed_is_not_restarted() {
    for (name, current) in [
        ("building", r#"{"indexed": false, "building": true}"#),
        ("rebuilding", r#"{"indexed": true, "building": true}"#),
        ("indexed", r#"{"indexed": true, "building": false}"#),
        (
            "failed",
            r#"{"indexed": false, "building": false, "error": "no driver"}"#,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let engine = engine(&dir, state(current), state(current)).await;
        let _ = definition(&engine).await;
        let events = folder_events(&engine).await;
        assert!(events.is_empty(), "{name}: {events:?}");
    }
}

/// A ridx that has just started takes the index on disk as current. It is told of the manifest,
/// which makes it compare the index with the files (#2373), unless it is at work already or has
/// no index to compare.
#[cfg(unix)]
#[tokio::test]
async fn a_loaded_index_is_checked_when_the_server_starts() {
    for (name, current, told) in [
        ("loaded", r#"{"indexed": true, "building": false}"#, true),
        (
            "rebuilding",
            r#"{"indexed": true, "building": true}"#,
            false,
        ),
        (
            "pending",
            r#"{"indexed": true, "pendingChanges": true}"#,
            false,
        ),
        (
            "first build",
            r#"{"indexed": false, "building": true}"#,
            false,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Cargo.toml"), "[workspace]\n").unwrap();
        let engine = engine(&dir, state(current), state(current)).await;
        engine.check_loaded_indexes().await.unwrap();
        let events = engine.send_request("test/events", json!({})).await.unwrap();
        let events: Vec<&Value> = events["result"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["method"] == "workspace/didChangeWatchedFiles")
            .collect();
        assert_eq!(events.len(), usize::from(told), "{name}: {events:?}");
        for event in events {
            let change = &event["params"]["changes"][0];
            assert!(
                change["uri"].as_str().unwrap().ends_with("/Cargo.toml"),
                "{change}"
            );
            assert_eq!(change["type"], 2);
        }
    }
}

/// A safe delete is refused for the idle root, with its build started and said so.
#[cfg(unix)]
#[tokio::test]
async fn a_safe_delete_for_an_idle_root_starts_its_build() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(&dir, state(IDLE), state(IDLE)).await;
    let params = json!({"textDocument": {"uri": "file:///w/a.rs"},
                        "position": {"line": 0, "character": 0}});
    let error = engine.ridx_safe_delete(&params).await.unwrap().unwrap_err();
    let text = format!("{error}");
    assert!(text.contains("was just started"), "{text}");
    assert_eq!(folder_events(&engine).await.len(), 2);
}
