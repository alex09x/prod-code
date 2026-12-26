/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::*;

#[tokio::test]
async fn selected_outputs_do_not_hide_upstream_index_and_limit_warnings() {
    let plan = plan::Plan::parse(json!({"outputs":["body"],"steps":[
        {"id":"find","tool":"symbols"},
        {"id":"body","tool":"code_definition"}
    ]}))
    .unwrap();
    let report = runner::run(plan, |tool, _| async move {
        Ok(if tool == "symbols" {
            json!({"items":[],"truncated":true,"exhaustive":false,"indexing_notes":["indexing"],"answer_final":false})
        } else {
            json!({"text":"body"})
        })
    })
    .await;
    assert_eq!(report["status"], "partial");
    assert!(report["steps"][0].get("value").is_none());
    assert_eq!(
        report["steps"][0]["warnings"],
        json!([
            "index_may_be_incomplete",
            "candidate_or_match_limit",
            "search_not_exhaustive"
        ])
    );
    assert_eq!(report["steps"][1]["value"]["text"], "body");
}

#[test]
fn text_only_protocol_results_remain_compatible() {
    let result = McpToolCallResult::text("plain");
    let value = serde_json::to_value(result).unwrap();
    assert!(value.get("structuredContent").is_none());
    let parsed: McpToolCallResult = serde_json::from_value(value).unwrap();
    assert!(parsed.structured_content.is_none());
}

#[test]
fn indexing_notes_have_a_structured_channel_without_losing_text_or_prior_fields() {
    let mut original = McpToolCallResult::text("body");
    original.structured_content = Some(json!({"existing":"kept"}));
    let notes = vec![
        crate::session::IndexingNote {
            text: "indexing (1 / 3, 33%) for 2 s".into(),
            retry_after_secs: Some(6),
            not_indexed: None,
            early: false,
        },
        crate::session::IndexingNote {
            text: "loading its project for 1 s".into(),
            retry_after_secs: Some(30),
            not_indexed: None,
            early: false,
        },
    ];
    let result = super::super::inspection_handlers::append_indexing_notes(original, notes);
    let structured = result.structured_content.unwrap();
    assert_eq!(structured["existing"], "kept");
    // A tool's own structured answer is not overwritten with its text.
    assert!(structured.get("text").is_none(), "{structured}");
    assert_eq!(
        structured["indexing_notes"],
        json!([
            "indexing (1 / 3, 33%) for 2 s",
            "loading its project for 1 s"
        ])
    );
    // The answer is final only when the slowest piece of work is done.
    assert_eq!(structured["answer_final"], false);
    assert_eq!(structured["retry_after_secs"], 30);
    assert_eq!(result.content.len(), 3);
    let McpContentItem::Text { text } = &result.content[1];
    assert_eq!(
        text,
        "(the language server was still indexing (1 / 3, 33%) for 2 s when asked: this answer may be incomplete, and an empty list is not final. Ask again in about 6 s.)"
    );
}

#[test]
fn a_server_that_does_not_report_is_not_proven_final_and_has_no_time_to_come_back_at() {
    let silent = crate::session::IndexingNote {
        text: "the server does not say whether it is still indexing".into(),
        retry_after_secs: None,
        not_indexed: None,
        early: false,
    };
    let result = super::super::inspection_handlers::append_indexing_notes(
        McpToolCallResult::text("body"),
        vec![silent.clone()],
    );
    let structured = result.structured_content.unwrap();
    assert_eq!(structured["answer_final"], false);
    // A host that reads only the structured channel still gets the answer (#2114).
    assert_eq!(structured["text"], "body");
    assert!(
        structured.get("retry_after_secs").is_none(),
        "nothing to wait for: {structured}"
    );
    let McpContentItem::Text { text } = &result.content[1];
    assert!(
        text.contains("does not say whether it is still indexing"),
        "{text}"
    );
    assert!(text.contains("an empty list is not proven final"), "{text}");
    assert!(!text.contains("Ask again"), "no timer: {text}");
    assert!(!silent.is_busy());

    // Beside work that was reported, the time to come back at is that work's.
    let busy = crate::session::IndexingNote {
        text: "indexing for 2 s".into(),
        retry_after_secs: Some(12),
        not_indexed: None,
        early: false,
    };
    let both = super::super::inspection_handlers::indexing_structured(&[silent, busy]);
    assert_eq!(both["retry_after_secs"], 12);
}

/// Uses in a target the index lacks are missing from the answer: it names the target and gives
/// no time to come back at (#2411).
#[test]
fn an_index_without_some_targets_is_named_under_the_answer() {
    let not_indexed = prod_code_protocol::readiness::NotIndexed {
        targets: "`b` of b (a does not compile)".into(),
        mendable: true,
        left: None,
    };
    let lacking = crate::session::IndexingNote {
        text: prod_code_protocol::readiness::Busy::not_indexed(not_indexed.clone()).describe(),
        retry_after_secs: None,
        not_indexed: Some(not_indexed),
        early: false,
    };
    let result = super::super::inspection_handlers::append_indexing_notes(
        McpToolCallResult::text("Found 1 reference(s)"),
        vec![lacking],
    );
    let McpContentItem::Text { text } = &result.content[1];
    assert!(text.contains("no data for `b` of b"), "{text}");
    assert!(text.contains("uses there can be missing"), "{text}");
    assert!(!text.contains("Ask again"), "{text}");
    let structured = result.structured_content.unwrap();
    assert_eq!(structured["answer_final"], false);
    assert!(structured.get("retry_after_secs").is_none());
}

/// An answer that did not wait for a change names it and is not asked for again.
#[test]
fn an_early_answer_does_not_ask_for_a_second_question() {
    let early = crate::session::IndexingNote {
        text: "src/a.rs changed. This answer goes by its saved text".into(),
        retry_after_secs: None,
        not_indexed: None,
        early: true,
    };
    let result = super::super::inspection_handlers::append_indexing_notes(
        McpToolCallResult::text("src/b.rs:3"),
        vec![early.clone()],
    );
    let structured = result.structured_content.unwrap();
    assert!(structured.get("answer_final").is_none(), "{structured}");
    assert!(structured.get("retry_after_secs").is_none(), "{structured}");
    // Nor does a workflow with such a step end as a partial one.
    let warnings = super::metadata::warnings(&structured);
    assert_eq!(warnings, ["latest_changes_not_indexed"]);
    assert!(!super::metadata::partial(&warnings));
    let McpContentItem::Text { text } = &result.content[1];
    assert_eq!(
        text,
        "(src/a.rs changed. This answer goes by its saved text.)"
    );

    // Another question of the same call waited in vain: that one is to be asked again.
    let behind = crate::session::IndexingNote {
        text: "rebuilding its index for 12 s".into(),
        retry_after_secs: Some(20),
        not_indexed: None,
        early: false,
    };
    let members = super::super::inspection_handlers::indexing_structured(&[early, behind]);
    assert_eq!(members["answer_final"], false);
    assert_eq!(members["retry_after_secs"], 20);
    let warnings = super::metadata::warnings(&members.clone().into());
    assert_eq!(warnings, ["index_may_be_incomplete"]);
    assert_eq!(members["indexing_notes"].as_array().unwrap().len(), 2);
}

#[test]
fn an_answer_without_notes_gets_no_finality_members() {
    let result = super::super::inspection_handlers::append_indexing_notes(
        McpToolCallResult::text("body"),
        Vec::new(),
    );
    assert!(result.structured_content.is_none());
    assert_eq!(result.content.len(), 1);
}

#[tokio::test]
async fn warning_metadata_and_memory_failures_still_obey_output_budget() {
    let steps = (0..16)
        .map(|i| json!({"id":format!("s{i:047}"),"tool":"symbols","on_error":"continue"}))
        .collect::<Vec<_>>();
    let plan = plan::Plan::parse(json!({"max_bytes":4096,"steps":steps})).unwrap();
    let report = runner::run(plan, |_, _| async {
        Ok(json!({"text":"x".repeat(270_000),"truncated":true,"exhaustive":false,"indexing_notes":["indexing"],"answer_final":false}))
    }).await;
    assert!(serde_json::to_vec(&report).unwrap().len() <= 4096);
    for (index, step) in report["steps"].as_array().unwrap().iter().enumerate() {
        let inline = step["warnings"]
            .as_array()
            .is_some_and(|warnings| warnings.contains(&json!("index_may_be_incomplete")));
        let compacted = report["warning_steps"]["index_may_be_incomplete"]
            .as_array()
            .is_some_and(|steps| steps.contains(&json!(index)));
        assert!(inline || compacted);
    }
}

#[tokio::test]
async fn iteration_warnings_are_preserved_even_when_the_values_are_not_selected() {
    let plan = plan::Plan::parse(json!({"outputs":["last"],"steps":[
        {"id":"items","tool":"code_slice","for_each":[1,2]},
        {"id":"last","tool":"code_hover"}
    ]}))
    .unwrap();
    let report = runner::run(plan, |tool, _| async move {
        Ok(if tool == "code_slice" {
            json!({"text":"body","incomplete":true,"coverage":{"unexpanded":2}})
        } else {
            json!({"text":"hover"})
        })
    })
    .await;
    assert!(report["steps"][0].get("value").is_none());
    assert_eq!(
        report["steps"][0]["warnings"],
        json!(["operation_incomplete", "dependency_boundary"])
    );
    assert_eq!(report["status"], "partial");
}
