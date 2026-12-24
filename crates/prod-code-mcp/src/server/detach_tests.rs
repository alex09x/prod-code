/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! #2089: a run longer than the detach window answers with its ID and keeps going; its result
//! is returned by `code_run_result`, once.

use super::*;

fn text(value: &Value) -> String {
    value
        .pointer("/content/0/text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// A detached run without a budget of its own gets its command's, not the 150 s of one call,
/// which ended it before the 240 s window; a budget the caller named is kept.
#[test]
fn a_detached_run_outlives_the_budget_of_one_call() {
    use crate::server::dispatch::{MCP_TOOL_CALL_TIMEOUT, resolve_tool_call_timeout};
    let call = |arguments: Value| serde_json::json!({"method": "tools/call", "params": {"name": "code_test", "arguments": arguments}});
    let budget =
        |request: &Value| resolve_tool_call_timeout("code_test", &request["params"]["arguments"]);
    let mut bare = call(serde_json::json!({"filter": "x"}));
    assert_eq!(budget(&bare), MCP_TOOL_CALL_TIMEOUT);
    assert!(MCP_TOOL_CALL_TIMEOUT < DEFAULT_DETACH_AFTER);
    give_run_its_budget(&mut bare);
    assert_eq!(budget(&bare), DETACHED_RUN_BUDGET);
    assert!(budget(&bare) > DEFAULT_DETACH_AFTER);
    assert_eq!(bare["params"]["arguments"]["filter"], "x");
    for named in [
        serde_json::json!({"timeout_secs": 30}),
        serde_json::json!({"timeout_millis": 9000}),
    ] {
        let mut request = call(named.clone());
        let before = budget(&request);
        give_run_its_budget(&mut request);
        assert_eq!(budget(&request), before, "{named}");
        assert_eq!(request["params"]["arguments"], named);
    }
}

fn run_id(answer: &Value) -> String {
    let text = text(answer);
    let start = text.find("`run-").expect("a run ID") + 1;
    let end = start + text[start..].find('`').unwrap();
    text[start..end].to_string()
}

#[test]
fn only_command_tools_are_detached_and_zero_turns_it_off() {
    assert_eq!(
        detach_after("code_test", &json!({})),
        Some(DEFAULT_DETACH_AFTER)
    );
    assert_eq!(
        detach_after("code_exec", &json!({"detach_after_secs": 30})),
        Some(Duration::from_secs(30))
    );
    assert_eq!(
        detach_after("code_exec", &json!({"detach_after_secs": 0})),
        None
    );
    assert_eq!(detach_after("code_definition", &json!({})), None);
}

#[tokio::test]
async fn a_run_that_finishes_in_time_is_answered_as_it_was() {
    let result = json!({"content": [{"type": "text", "text": "ok"}], "isError": false});
    let expected = result.clone();
    let answer = run_detachable("code_exec", Duration::from_secs(5), async move { result }).await;
    assert_eq!(answer, expected);
}

#[tokio::test]
async fn a_long_run_answers_with_its_id_and_its_result_is_returned_once() {
    let (release, released) = tokio::sync::oneshot::channel::<()>();
    let answer = run_detachable("code_test", Duration::from_millis(50), async move {
        let _ = released.await;
        json!({"content": [{"type": "text", "text": "5 passed"}], "isError": false})
    })
    .await;
    assert_eq!(answer["isError"], json!(false), "{answer}");
    assert!(text(&answer).contains("code_run_result"), "{answer}");
    let id = run_id(&answer);

    let pending = run_result(&json!({"run": id, "wait_secs": 0})).await;
    assert!(text(&pending).contains("still running"), "{pending}");

    release.send(()).unwrap();
    let done = run_result(&json!({"run": id, "wait_secs": 5})).await;
    assert_eq!(text(&done), "5 passed", "{done}");

    let again = run_result(&json!({"run": id})).await;
    assert_eq!(again["isError"], json!(true), "{again}");
    assert!(text(&again).contains("no run"), "{again}");
}

/// A host that cancels a call ends its command: the ID was never given to anybody, so the run
/// went on unseen and the host's next try ran the command a second time (#2413).
#[tokio::test]
async fn a_call_cancelled_before_its_answer_ends_the_run() {
    struct Ended(Option<tokio::sync::oneshot::Sender<()>>);
    impl Drop for Ended {
        fn drop(&mut self) {
            let _ = self.0.take().unwrap().send(());
        }
    }
    let (ended, end) = tokio::sync::oneshot::channel();
    let (started, start) = tokio::sync::oneshot::channel();
    let guard = Ended(Some(ended));
    let call = tokio::spawn(run_detachable(
        "code_exec",
        Duration::from_secs(60),
        async move {
            let _guard = guard;
            let _ = started.send(());
            std::future::pending::<Value>().await
        },
    ));
    start.await.unwrap();
    call.abort();
    tokio::time::timeout(Duration::from_secs(5), end)
        .await
        .expect("the run is ended with its call")
        .unwrap();
}

/// The host may drop a call it already has the answer of: the run it names goes on.
#[tokio::test]
async fn a_run_answered_with_its_id_outlives_the_call_and_is_held_until_taken() {
    let (release, released) = tokio::sync::oneshot::channel::<()>();
    let call = tokio::spawn(run_detachable(
        "code_exec",
        Duration::from_millis(20),
        async move {
            let _ = released.await;
            json!({"content": [{"type": "text", "text": "built"}], "isError": false})
        },
    ));
    let id = run_id(&call.await.unwrap());
    assert!(
        holds_detached_runs(),
        "a reload waits for a run still going"
    );
    release.send(()).unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(holds_detached_runs(), "and for a result not taken yet");
    let done = run_result(&json!({"run": id, "wait_secs": 5})).await;
    assert_eq!(text(&done), "built", "{done}");
}

#[tokio::test]
async fn a_result_call_without_a_run_is_an_error() {
    let answer = run_result(&json!({})).await;
    assert_eq!(answer["isError"], json!(true));
}

fn workflow(steps: Value) -> Value {
    json!({"steps": steps})
}

#[test]
fn a_workflow_is_detached_only_when_it_builds() {
    let read = workflow(json!([{"id":"a","tool":"code_definition"}]));
    assert_eq!(detach_after("code_workflow", &read), None);
    for tool in ["verify", "verify_changed"] {
        let build = workflow(json!([{"id":"a","tool":"grep"},{"id":"b","tool":tool}]));
        assert_eq!(
            detach_after("code_workflow", &build),
            Some(DEFAULT_DETACH_AFTER)
        );
    }
}

/// The plan refuses unknown fields, so the budget is never given as `timeout_millis`.
#[test]
fn a_detached_workflow_keeps_its_arguments() {
    for arguments in [
        json!({"timeout_ms": 200000, "steps": []}),
        json!({"steps": [], "detach_after_secs": 30}),
    ] {
        let mut request = json!({"method":"tools/call","params":{"name":"code_workflow","arguments":arguments.clone()}});
        give_run_its_budget(&mut request);
        assert_eq!(request["params"]["arguments"], arguments);
    }
}

/// A verify step still running after the 240 s window is answered with a run ID.
#[tokio::test(start_paused = true)]
async fn a_workflow_verify_longer_than_the_window_is_detached_and_returned_once() {
    let args = workflow(json!([{"id":"v","tool":"verify"}]));
    let after = detach_after("code_workflow", &args).unwrap();
    let started = Instant::now();
    let answer = run_detachable("code_workflow", after, async {
        tokio::time::sleep(Duration::from_secs(300)).await;
        json!({"content":[{"type":"text","text":"{\"steps\":[{\"id\":\"v\"}]}"}],"isError":false})
    })
    .await;
    assert_eq!(started.elapsed(), Duration::from_secs(240));
    assert!(
        text(&answer).contains("code_workflow is still running"),
        "{answer}"
    );
    let id = run_id(&answer);
    let done = run_result(&json!({"run": id, "wait_secs": 120})).await;
    assert!(text(&done).contains("\"steps\""), "{done}");
    assert_eq!(done["isError"], json!(false));
    let again = run_result(&json!({"run": id})).await;
    assert_eq!(again["isError"], json!(true));
}
