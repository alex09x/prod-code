/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::tracker::Readiness;
use super::types::{
    Busy, ReadySignal, ReadyState, SETTLE, is_empty_answer, needs_index, pyright_found_sources,
};
use serde_json::json;
use std::time::{Duration, Instant};

fn progress(token: &str, value: serde_json::Value) -> serde_json::Value {
    json!({ "jsonrpc": "2.0", "method": "$/progress", "params": { "token": token, "value": value } })
}

fn progress_create(token: &str) -> serde_json::Value {
    json!({ "jsonrpc": "2.0", "id": 1, "method": "window/workDoneProgress/create", "params": { "token": token } })
}

#[tokio::test]
async fn work_begun_and_not_ended_is_busy_until_it_ends() {
    let ready = Readiness::new(ReadySignal::Progress);
    assert_eq!(
        ready.busy().map(|b| b.title),
        Some("starting".to_string()),
        "a progress server is given a moment to begin"
    );
    ready.on_message(&json!({ "jsonrpc": "2.0", "id": 1, "method": "window/workDoneProgress/create", "params": { "token": "backgroundIndexProgress" } }));
    ready.on_message(&progress(
        "backgroundIndexProgress",
        json!({ "kind": "begin", "title": "indexing", "percentage": 0 }),
    ));
    ready.on_message(&progress(
        "backgroundIndexProgress",
        json!({ "kind": "report", "message": "1234/5000", "percentage": 25 }),
    ));
    let busy = ready.busy().expect("indexing");
    assert_eq!(
        (
            busy.title.as_str(),
            busy.message.as_deref(),
            busy.percentage
        ),
        ("indexing", Some("1234/5000"), Some(25))
    );
    assert!(
        busy.describe()
            .starts_with("indexing (1234/5000, 25%) for ")
    );
    ready.on_message(&progress(
        "backgroundIndexProgress",
        json!({ "kind": "end" }),
    ));
    assert_eq!(ready.busy(), None);
}

#[tokio::test]
async fn a_wait_ends_when_the_work_ends_or_when_the_time_is_up() {
    let ready = std::sync::Arc::new(Readiness::new(ReadySignal::Progress));
    ready.on_message(&progress(
        "7",
        json!({ "kind": "begin", "title": "Setting up workspace", "message": "Loading packages..." }),
    ));
    let still = ready
        .wait(Duration::from_millis(150))
        .await
        .expect("still loading");
    assert_eq!(still.message.as_deref(), Some("Loading packages..."));

    let ending = std::sync::Arc::clone(&ready);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        ending.on_message(&progress(
            "7",
            json!({ "kind": "end", "message": "Finished loading packages." }),
        ));
    });
    let started = Instant::now();
    assert_eq!(ready.wait(Duration::from_secs(10)).await, None);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "woken by the end, not the limit"
    );
}

#[tokio::test]
async fn work_created_but_not_yet_begun_is_busy() {
    let ready = Readiness::new(ReadySignal::Progress);
    ready.on_message(&json!({ "jsonrpc": "2.0", "id": 1, "method": "window/workDoneProgress/create", "params": { "token": 9 } }));
    assert_eq!(ready.busy().map(|b| b.title), Some("starting".to_string()));
    ready.on_message(&json!({ "jsonrpc": "2.0", "method": "$/progress", "params": { "token": 9, "value": { "kind": "begin", "title": "Setting up workspace" } } }));
    assert_eq!(
        ready.busy().map(|b| b.title),
        Some("Setting up workspace".to_string())
    );
    ready.on_message(&json!({ "jsonrpc": "2.0", "method": "$/progress", "params": { "token": 9, "value": { "kind": "end" } } }));
    assert_eq!(ready.busy(), None);
}

#[tokio::test]
async fn a_numeric_token_and_an_end_without_a_begin_are_taken_in() {
    let ready = Readiness::new(ReadySignal::Progress);
    ready.on_message(&progress("x", json!({ "kind": "end" })));
    ready.on_message(&json!({ "jsonrpc": "2.0", "method": "$/progress", "params": { "token": 42, "value": { "kind": "begin", "title": "Loading" } } }));
    assert_eq!(ready.busy().map(|b| b.title), Some("Loading".to_string()));
    ready.on_message(&json!({ "jsonrpc": "2.0", "method": "$/progress", "params": { "token": 42, "value": { "kind": "end" } } }));
    assert_eq!(
        ready.busy(),
        None,
        "progress was seen, so no settle window either"
    );
}

/// The server answers without a new file until it has listed its project again. It may be at an
/// earlier list when the file is added, and the line of that one does not count.
#[test]
fn a_log_server_is_busy_until_it_has_listed_an_added_file() {
    let pyright = Readiness::new(ReadySignal::Log(pyright_found_sources));
    let line = json!({ "jsonrpc": "2.0", "method": "window/logMessage", "params": { "type": 4, "message": "Found 7 source files" } });
    let answer = |id: &str| json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601 } });
    let busy = || pyright.busy().map(|busy| busy.title);
    let listing = Some("listing its files".to_string());
    pyright.on_message(&line);
    let first = pyright.file_added().expect("it is told in its log");
    let second = pyright.file_added().expect("it is told in its log");
    assert_eq!(busy(), listing);
    assert!(pyright.known());
    assert!(pyright.takes_answer(&answer(&first)));
    pyright.on_message(&line);
    assert_eq!(
        busy(),
        listing,
        "the server has not heard of the second file"
    );
    assert!(pyright.takes_answer(&answer(&second)));
    assert_eq!(busy(), listing);
    pyright.on_message(&line);
    assert_eq!(busy(), None);
    assert!(!pyright.takes_answer(&json!({ "jsonrpc": "2.0", "id": 7, "result": null })));
}

#[tokio::test]
async fn a_log_server_is_busy_until_its_line_and_others_never() {
    let pyright = Readiness::new(ReadySignal::Log(pyright_found_sources));
    assert!(pyright.known());
    assert_eq!(
        pyright.busy().and_then(|b| b.message),
        Some("setting up its project".to_string())
    );
    pyright.on_message(&json!({ "jsonrpc": "2.0", "method": "window/logMessage", "params": { "type": 4, "message": "Assuming Python version 3.10.12.final.0" } }));
    assert!(pyright.busy().is_some());
    pyright.on_message(&json!({ "jsonrpc": "2.0", "method": "window/logMessage", "params": { "type": 4, "message": "Found 20000 source files" } }));
    assert_eq!(pyright.busy(), None);
    assert!(!pyright.working());
    // The type check of its files goes on after the line, and needs no question to wait.
    pyright.on_message(&progress_create("check"));
    pyright.on_message(&progress(
        "check",
        json!({ "kind": "begin", "title": "182 files to analyze" }),
    ));
    assert_eq!(pyright.busy(), None);
    assert_eq!(pyright.wait(Duration::from_secs(5)).await, None);
    assert!(pyright.working(), "a health probe sees the work");
    pyright.on_message(&progress("check", json!({ "kind": "end" })));
    assert!(!pyright.working());

    let unknown = Readiness::new(ReadySignal::Unknown);
    assert!(!unknown.known());
    assert_eq!(unknown.file_added(), None, "it logs no such line");
    assert_eq!(unknown.busy(), None);
    assert_eq!(unknown.wait(Duration::from_secs(5)).await, None);
    assert!(Readiness::new(ReadySignal::HoldsQuestions).busy().is_none());
}

#[test]
fn the_pyright_line_and_the_index_queries_are_recognised() {
    assert!(pyright_found_sources("Found 2000 source files"));
    assert!(pyright_found_sources("Found 1 source file"));
    assert!(pyright_found_sources("No source files found."));
    assert!(!pyright_found_sources("Found pyproject.toml"));
    assert!(needs_index("workspace/symbol") && needs_index("textDocument/references"));
    assert!(needs_index("textDocument/definition"));
    assert!(!needs_index("textDocument/documentSymbol") && !needs_index("textDocument/hover"));
}

#[test]
fn busy_goes_over_the_wire_without_empty_members() {
    let busy = Busy {
        title: "indexing".to_string(),
        message: None,
        percentage: Some(40),
        for_ms: 3200,
        unreported: false,
        not_indexed: None,
        early: None,
    };
    let json = serde_json::to_value(&busy).unwrap();
    assert_eq!(
        json,
        json!({ "title": "indexing", "percentage": 40, "for_ms": 3200 })
    );
    assert_eq!(serde_json::from_value::<Busy>(json).unwrap(), busy);
    assert_eq!(busy.describe(), "indexing (40%) for 3 s");
}

#[test]
fn a_server_that_does_not_report_is_a_note_of_its_own_kind() {
    let note = Busy::unreported(4200);
    assert!(note.unreported);
    assert_eq!(
        note.describe(),
        "the server does not say whether it is still indexing"
    );
    // On the wire it carries the flag; an older reader that does not know it still reads a Busy,
    // and one written by an older gateway reads as work that was reported.
    let json = serde_json::to_value(&note).unwrap();
    assert_eq!(json["unreported"], true);
    assert_eq!(serde_json::from_value::<Busy>(json).unwrap(), note);
    // One about targets the index lacks says more, and is of the same kind to an older reader.
    let lacking = Busy::not_indexed(super::NotIndexed {
        targets: "`b` of b (a does not compile)".to_string(),
        mendable: true,
        left: None,
    });
    assert!(lacking.unreported);
    assert_eq!(
        lacking.describe(),
        "the index has no data for `b` of b (a does not compile)"
    );
    let json = serde_json::to_value(&lacking).unwrap();
    assert_eq!(serde_json::from_value::<Busy>(json).unwrap(), lacking);
    let advice = |mendable| {
        let targets = "`b` of b".to_string();
        super::NotIndexed {
            targets,
            mendable,
            left: None,
        }
        .advice("code_grep", "code_check")
    };
    assert!(advice(true).ends_with("fix the errors code_check shows and ask again"));
    assert!(advice(false).ends_with("Look for the name with code_grep"));
    let old = json!({ "title": "indexing", "for_ms": 1000 });
    assert!(!serde_json::from_value::<Busy>(old).unwrap().unreported);
}

#[tokio::test]
async fn only_a_server_that_was_expected_to_report_and_did_not_is_unreported() {
    let silent = |signal| Readiness::with_settle(signal, Duration::from_millis(30));
    let starting = Readiness::with_settle(ReadySignal::Progress, Duration::from_secs(60));
    assert!(
        starting.unreported().is_none(),
        "within its settle window it is starting, not silent"
    );
    let quiet = silent(ReadySignal::Progress);
    tokio::time::sleep(Duration::from_millis(60)).await;
    let note = quiet.unreported().expect("silent past the window");
    assert!(note.unreported);

    // A server that reported is not unreported, whether it is working or done.
    let reporting = silent(ReadySignal::Progress);
    reporting.on_message(&progress_create("t"));
    reporting.on_message(&progress(
        "t",
        json!({ "kind": "begin", "title": "Indexing" }),
    ));
    assert!(reporting.unreported().is_none());
    reporting.on_message(&progress("t", json!({ "kind": "end" })));
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(reporting.unreported().is_none(), "it has said it is done");

    // Nothing was expected of a server with no signal, and one that holds questions is ready.
    let unknown = silent(ReadySignal::Unknown);
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(unknown.unreported().is_none());
    assert!(silent(ReadySignal::HoldsQuestions).unreported().is_none());
}

#[test]
fn an_answer_is_empty_when_it_has_no_result_a_list_or_an_object_to_show() {
    for empty in [
        json!({ "id": 1, "result": null }),
        json!({ "id": 1 }),
        json!({ "id": 1, "result": [] }),
        json!({ "id": 1, "result": {} }),
    ] {
        assert!(is_empty_answer(&empty), "{empty}");
    }
    for filled in [
        json!({ "id": 1, "result": [ { "name": "a" } ] }),
        json!({ "id": 1, "result": { "contents": "x" } }),
        json!({ "id": 1, "result": 0 }),
        json!({ "id": 1, "error": { "code": -32601, "message": "no" } }),
    ] {
        assert!(!is_empty_answer(&filled), "{filled}");
    }
}

#[test]
fn the_time_to_ask_again_comes_from_the_progress_and_stays_within_bounds() {
    let busy = |percentage: Option<u64>, for_ms: u64| Busy {
        title: "indexing".to_string(),
        message: None,
        percentage,
        for_ms,
        unreported: false,
        not_indexed: None,
        early: None,
    };
    // 40% in 12 s: 18 s still to go.
    assert_eq!(busy(Some(40), 12_000).retry_after_secs(), 18);
    // Nothing known: the default of 30 s, also at 0% and with no time run.
    assert_eq!(busy(None, 5_000).retry_after_secs(), 30);
    assert_eq!(busy(Some(0), 5_000).retry_after_secs(), 30);
    assert_eq!(busy(Some(50), 0).retry_after_secs(), 30);
    // Nearly done: not under 5 s. Barely begun: not over 60 s. Done: the default, clamped.
    assert_eq!(busy(Some(99), 10_000).retry_after_secs(), 5);
    assert_eq!(busy(Some(1), 10_000).retry_after_secs(), 60);
    assert_eq!(busy(Some(100), 10_000).retry_after_secs(), 30);
}

#[tokio::test]
async fn a_longer_settle_window_holds_until_late_progress_begins() {
    let ready = Readiness::with_settle(ReadySignal::Progress, Duration::from_millis(900));
    assert!(ready.known());
    assert_eq!(ready.state().as_str(), "loading");

    // Past the default 500 ms settle window, a server with a 900 ms settle window is still held.
    tokio::time::sleep(SETTLE + Duration::from_millis(100)).await;
    assert_eq!(ready.busy().map(|b| b.title), Some("starting".to_string()));
    assert!(ready.known());

    ready.on_message(&progress(
        "idx",
        json!({ "kind": "begin", "title": "Indexing" }),
    ));
    assert_eq!(ready.state().as_str(), "indexing");
    ready.on_message(&progress("idx", json!({ "kind": "end" })));
    assert_eq!(ready.state(), ReadyState::Ready);
    assert_eq!(ready.state().as_str(), "ready");
    assert!(ready.known());
}

#[tokio::test]
async fn a_progress_server_that_never_speaks_becomes_unknown_after_its_settle_window() {
    let ready = Readiness::with_settle(ReadySignal::Progress, Duration::from_millis(80));
    assert!(ready.known());
    assert!(ready.busy().is_some());

    assert_eq!(ready.wait(Duration::from_millis(400)).await, None);
    assert_eq!(ready.state(), ReadyState::Unknown);
    assert_eq!(ready.state().as_str(), "unknown");
    assert!(!ready.known());
}

#[tokio::test]
async fn several_tokens_at_once_stay_busy_until_every_open_token_ends() {
    let ready = Readiness::new(ReadySignal::Progress);
    // Unbegun create token alongside real work does not mask the begun work's detail (#1970).
    ready.on_message(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "window/workDoneProgress/create",
        "params": { "token": "pending" }
    }));
    ready.on_message(&progress(
        "reload",
        json!({ "kind": "begin", "title": "Reloading Package" }),
    ));
    ready.on_message(&progress(
        "index",
        json!({ "kind": "begin", "title": "Indexing", "message": "0 / 3", "percentage": 0 }),
    ));
    ready.on_message(&progress(
        "index",
        json!({ "kind": "report", "message": "1 / 3", "percentage": 33 }),
    ));
    assert_eq!(
        ready.busy().map(|b| b.title),
        Some("Reloading Package".to_string())
    );

    // Reloading ends while Indexing continues through 66% -> still busy with Indexing's detail.
    ready.on_message(&progress("reload", json!({ "kind": "end" })));
    let busy = ready.busy().expect("still indexing");
    assert_eq!(
        (
            busy.title.as_str(),
            busy.message.as_deref(),
            busy.percentage
        ),
        ("Indexing", Some("1 / 3"), Some(33))
    );
    assert!(busy.describe().starts_with("Indexing (1 / 3, 33%) for "));

    ready.on_message(&progress(
        "index",
        json!({ "kind": "report", "message": "2 / 3", "percentage": 66 }),
    ));
    assert_eq!(ready.busy().and_then(|b| b.percentage), Some(66));

    // Indexing ends, but `pending` never ended -> wait times out with `pending` still open.
    ready.on_message(&progress("index", json!({ "kind": "end" })));
    let leftover = ready
        .wait(Duration::from_millis(120))
        .await
        .expect("unended token keeps tracker busy");
    assert_eq!(leftover.title, "starting");

    ready.on_message(&progress("pending", json!({ "kind": "end" })));
    assert_eq!(ready.state(), ReadyState::Ready);
}
