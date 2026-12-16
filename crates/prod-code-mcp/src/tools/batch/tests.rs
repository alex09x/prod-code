/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::*;

#[tokio::test]
async fn definition_timeout_batch_preserves_partial_results() {
    let symbols = vec!["Slow".into(), "Fast".into(), "Last".into()];
    let mut attempted = Vec::new();
    let result = run_symbol_batch(
        "code_definition",
        serde_json::json!({ "symbols": symbols, "budget_ms": 120 }),
        &symbols,
        |args| {
            let symbol = args["symbol"].as_str().unwrap().to_owned();
            attempted.push(symbol.clone());
            assert!(args.get("symbols").is_none());
            if symbol == "Slow" {
                assert!(args["budget_ms"].as_u64().unwrap() <= 40);
            }
            async move {
                if symbol == "Slow" {
                    std::future::pending::<()>().await;
                }
                Ok(McpToolCallResult::text(format!("definition of {symbol}")))
            }
        },
    )
    .await
    .unwrap();
    assert_eq!(attempted, symbols, "every symbol must get an attempt");
    assert!(!result.is_error, "later successes must be retained");
    let McpContentItem::Text { text } = &result.content[0];
    assert!(text.contains("Timed out on symbol 1/3 (`Slow`)"), "{text}");
    assert!(text.contains("definition of Fast"), "{text}");
    assert!(text.contains("definition of Last"), "{text}");
    assert!(
        text.contains("retry"),
        "timeout must say what to do: {text}"
    );
}

#[tokio::test]
async fn symbol_timeout_regression_reports_every_failure() {
    let symbols = vec!["Slow".into(), "AlsoSlow".into(), "Last".into()];
    let result = run_symbol_batch(
        "code_definition",
        serde_json::json!({ "budget_ms": 30 }),
        &symbols,
        |_| std::future::pending::<Result<McpToolCallResult>>(),
    )
    .await
    .unwrap();
    assert!(result.is_error);
    let McpContentItem::Text { text } = &result.content[0];
    for (idx, symbol) in symbols.iter().enumerate() {
        assert!(
            text.contains(&format!("Timed out on symbol {}/3 (`{symbol}`)", idx + 1)),
            "{text}"
        );
    }
}

#[tokio::test]
async fn unqualified_reference_batch_symbols_get_a_short_default_share() {
    let symbols = vec![
        "common_helper".to_string(),
        "crate::Model::field".to_string(),
        "Widget::run".to_string(),
    ];
    let observed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let observed_in_call = std::sync::Arc::clone(&observed);
    let result = run_symbol_batch(
        "code_references",
        serde_json::json!({ "symbols": symbols.clone() }),
        &symbols,
        move |args| {
            let symbol = args["symbol"].as_str().unwrap().to_string();
            let budget = args["budget_ms"].as_u64().unwrap();
            observed_in_call
                .lock()
                .unwrap()
                .push((symbol.clone(), budget));
            async move { Ok(McpToolCallResult::text(symbol)) }
        },
    )
    .await
    .unwrap();

    assert!(!result.is_error);
    {
        let observed = observed.lock().unwrap();
        assert_eq!(observed[0], ("common_helper".to_string(), 2000));
        assert!(observed[1].1 > 2000, "qualified lookups keep spare budget");
        assert!(observed[2].1 > 2000, "qualified lookups keep spare budget");
    }

    let explicit_budgets = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let explicit_in_call = std::sync::Arc::clone(&explicit_budgets);
    let result = run_symbol_batch(
        "code_references",
        serde_json::json!({ "symbols": symbols.clone(), "budget_secs": 9 }),
        &symbols,
        move |args| {
            let symbol = args["symbol"].as_str().unwrap().to_string();
            explicit_in_call
                .lock()
                .unwrap()
                .push((symbol.clone(), args["budget_ms"].as_u64().unwrap()));
            async move { Ok(McpToolCallResult::text(symbol)) }
        },
    )
    .await
    .unwrap();
    assert!(!result.is_error);
    assert!(
        explicit_budgets.lock().unwrap()[0].1 > 2000,
        "an explicit user budget overrides the default short share"
    );
}

/// A bare name that ran out of the batch's default 2 s says that it was the batch's default
/// and how to get more; a qualified name, a name with an explicit budget, and one that was
/// answered say nothing of the kind (#1985).
#[tokio::test]
async fn a_bare_name_out_of_its_default_share_says_where_the_2_seconds_came_from() {
    let busy = |_: serde_json::Value| async { Ok(McpToolCallResult::error("busy")) };
    let hint = |text: &str| text.contains("default 2 s share of a `symbols` batch");

    let symbols = vec!["common_helper".to_string(), "Widget::run".to_string()];
    let result = run_symbol_batch(
        "code_references",
        serde_json::json!({ "symbols": symbols.clone() }),
        &symbols,
        busy,
    )
    .await
    .unwrap();
    let McpContentItem::Text { text } = &result.content[0];
    let (bare, qualified) = text.split_once("=== [2/2]").expect("two sections");
    assert!(hint(bare), "{text}");
    assert!(!hint(qualified), "a qualified name keeps its share: {text}");

    let explicit = run_symbol_batch(
        "code_references",
        serde_json::json!({ "symbols": symbols.clone(), "budget_ms": 5000 }),
        &symbols,
        busy,
    )
    .await
    .unwrap();
    let McpContentItem::Text { text } = &explicit.content[0];
    assert!(!hint(text), "an explicit budget is the user's own: {text}");

    let answered = run_symbol_batch(
        "code_references",
        serde_json::json!({ "symbols": symbols.clone() }),
        &symbols,
        |args| async move {
            Ok(McpToolCallResult::text(
                args["symbol"].as_str().unwrap().to_string(),
            ))
        },
    )
    .await
    .unwrap();
    let McpContentItem::Text { text } = &answered.content[0];
    assert!(!hint(text), "an answered name needs no hint: {text}");
}

#[test]
fn extract_batch_symbols_deduplicates_and_preserves_order() {
    let args = serde_json::json!({
        "symbol": "Alpha::run",
        "symbols": ["Beta::run", "Alpha::run", "  Gamma::run  ", ""]
    });
    assert_eq!(
        extract_batch_symbols(&args),
        vec!["Alpha::run", "Beta::run", "Gamma::run"]
    );
}

#[tokio::test]
async fn multi_candidate_shared_budget_returns_partial_result_when_expired() {
    super::reference_deadline_tests::run().await;
}
