/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use crate::protocol::{McpContentItem, McpToolCallResult};
use anyhow::Result;
use std::net::SocketAddr;
use std::path::Path;

/// Extracts requested symbol names from `symbols: [...]` (and/or `symbol`) in order (#1123).
pub(crate) fn extract_batch_symbols(args: &serde_json::Value) -> Vec<String> {
    let mut out = Vec::new();
    let mut push_unique = |raw: &str| {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && !out.iter().any(|s| s == trimmed) {
            out.push(trimmed.to_string());
        }
    };

    if let Some(s) = args.get("symbol").and_then(|v| v.as_str()) {
        push_unique(s);
    } else if let Some(arr) = args.get("symbol").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(s) = item.as_str() {
                push_unique(s);
            }
        }
    }

    if let Some(arr) = args.get("symbols").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(s) = item.as_str() {
                push_unique(s);
            }
        }
    }
    out
}

/// Runs a read-only navigation tool across multiple symbols in a single batch call (#1123),
/// sharing the pooled gateway session and workspace sync across all symbols and reporting
/// per-symbol errors inline without failing the batch unless every symbol fails.
pub(crate) async fn execute_batch_symbols(
    remote: SocketAddr,
    workspace_root: &Path,
    tool_name: &str,
    base_args: serde_json::Value,
    symbols: &[String],
) -> Result<McpToolCallResult> {
    run_symbol_batch(tool_name, base_args, symbols, |args| {
        Box::pin(super::execution::execute_tool(
            remote,
            workspace_root,
            tool_name,
            args,
        ))
    })
    .await
}

async fn run_symbol_batch<F, Fut>(
    tool_name: &str,
    base_args: serde_json::Value,
    symbols: &[String],
    mut execute: F,
) -> Result<McpToolCallResult>
where
    F: FnMut(serde_json::Value) -> Fut,
    Fut: std::future::Future<Output = Result<McpToolCallResult>>,
{
    let total = symbols.len();
    let user_set_budget = base_args
        .get("budget_ms")
        .and_then(|v| v.as_u64())
        .is_some()
        || base_args
            .get("timeout_millis")
            .and_then(|v| v.as_u64())
            .is_some()
        || base_args
            .get("budget_secs")
            .or_else(|| base_args.get("timeout_secs"))
            .and_then(|v| v.as_u64())
            .is_some();
    let shared_budget = if let Some(ms) = base_args.get("budget_ms").and_then(|v| v.as_u64()) {
        std::time::Duration::from_millis(ms.max(1))
    } else if let Some(ms) = base_args.get("timeout_millis").and_then(|v| v.as_u64()) {
        std::time::Duration::from_millis(ms.max(1))
    } else if let Some(secs) = base_args
        .get("budget_secs")
        .or_else(|| base_args.get("timeout_secs"))
        .and_then(|v| v.as_u64())
    {
        std::time::Duration::from_secs(secs.clamp(1, 90))
    } else {
        crate::call_tree::DEFAULT_CALL_TREE_BUDGET
    };
    let path_scoped = has_path_hint(&base_args);
    let deadline = std::time::Instant::now() + shared_budget;
    // One section of text per symbol, so that a second attempt can replace its first answer.
    let mut sections: Vec<String> = Vec::with_capacity(total);
    let mut ran_out: Vec<usize> = Vec::new();
    let mut any_ok = false;

    for (idx, sym) in symbols.iter().enumerate() {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            sections.push(format!(
                "[Batch budget expired before symbol {}/{total} (`{sym}`); retry it alone or provide a path and position to narrow the lookup.]\n",
                idx + 1
            ));
            break;
        }
        // Reserve a share for every remaining symbol. Unused time from a fast lookup is
        // available to later ones, but one slow lookup cannot spend their shares (#1168).
        let share = remaining / u32::try_from(total - idx).unwrap_or(u32::MAX);
        // An unqualified references name can fan out to many declarations; keep one such
        // lookup from consuming a large default batch share. Explicit budgets stay in control.
        let short_reference_share = tool_name == "code_references"
            && !user_set_budget
            && !path_scoped
            && is_unqualified_symbol(sym);
        let share = if short_reference_share {
            share.min(std::time::Duration::from_secs(2))
        } else {
            share
        };
        let mut out = format!("=== [{}/{total}] {sym} ===\n", idx + 1);
        let started = std::time::Instant::now();
        let future = execute(symbol_args(&base_args, sym, share));
        let result = if short_reference_share {
            Ok(future.await)
        } else {
            tokio::time::timeout(share, future).await
        };
        match result {
            Ok(Ok(res)) => {
                if !res.is_error {
                    any_ok = true;
                } else if !short_reference_share && spent_its_share(started.elapsed(), share) {
                    // The tool's own timeout, at the share it was given.
                    ran_out.push(idx);
                }
                push_content(&mut out, &res);
                // The 2 s was this batch's default for a bare name, not the tool's 45 s: say so,
                // and how to get more (#1985).
                if short_reference_share && res.is_error {
                    out.push_str(SHORT_SHARE_HINT);
                    out.push('\n');
                }
            }
            Ok(Err(err)) => {
                out.push_str(&format!("Error: {err:#}\n"));
            }
            Err(_) => {
                ran_out.push(idx);
                out.push_str(&format!(
                    "[Timed out on symbol {}/{total} (`{sym}`) after its {:.1}s share of the {:.1}s batch budget; retry this symbol alone or provide its file and position to narrow the lookup. Run `prod-code cluster` if the gateway remains busy.]\n",
                    idx + 1,
                    share.as_secs_f64(),
                    shared_budget.as_secs_f64()
                ));
            }
        }
        sections.push(out);
    }

    // The first lookup in a checkout pays for what the others then share: the sync and the
    // server's start. It can run out of its share while the rest answer at once and leave most
    // of the budget unspent, so what is left goes to the lookups that ran out (#2006).
    for (position, &idx) in ran_out.iter().enumerate() {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining < MIN_SECOND_ATTEMPT {
            break;
        }
        let share = remaining / u32::try_from(ran_out.len() - position).unwrap_or(u32::MAX);
        let sym = &symbols[idx];
        let future = execute(symbol_args(&base_args, sym, share));
        if let Ok(Ok(res)) = tokio::time::timeout(share, future).await
            && !res.is_error
        {
            any_ok = true;
            let mut out = format!("=== [{}/{total}] {sym} ===\n", idx + 1);
            push_content(&mut out, &res);
            sections[idx] = out;
        }
    }

    let out = sections.join("\n");
    let trimmed = out.trim_end().to_string();
    if any_ok {
        Ok(McpToolCallResult::text(trimmed))
    } else {
        Ok(McpToolCallResult::error(trimmed))
    }
}

/// The least time worth giving a lookup that ran out of its share a second time.
const MIN_SECOND_ATTEMPT: std::time::Duration = std::time::Duration::from_millis(500);

/// The arguments of one symbol's call: the batch's own, with this symbol and its share.
fn symbol_args(
    base_args: &serde_json::Value,
    symbol: &str,
    share: std::time::Duration,
) -> serde_json::Value {
    let mut args = base_args.clone();
    if let Some(obj) = args.as_object_mut() {
        obj.remove("symbols");
        obj.insert(
            "symbol".into(),
            serde_json::Value::String(symbol.to_string()),
        );
        obj.insert(
            "budget_ms".into(),
            serde_json::json!((share.as_millis() as u64).max(1)),
        );
    }
    args
}

fn push_content(out: &mut String, res: &McpToolCallResult) {
    for item in &res.content {
        let McpContentItem::Text { text } = item;
        out.push_str(text.trim_end());
        out.push('\n');
    }
}

/// Whether a failed lookup failed by using up its share, the tool's own timeout included.
fn spent_its_share(elapsed: std::time::Duration, share: std::time::Duration) -> bool {
    elapsed.as_millis() * 10 >= share.as_millis() * 9
}

/// What a batch of references adds under a bare name that ran out of its default share.
const SHORT_SHARE_HINT: &str = "[This name had the default 2 s share of a `symbols` batch (an unqualified name can fan out to many declarations): pass `budget_ms`, give a path, or qualify it (`Type::name`) for more time.]";

fn is_unqualified_symbol(symbol: &str) -> bool {
    !symbol.contains("::") && !symbol.contains('.') && !symbol.contains('/')
}

fn has_path_hint(args: &serde_json::Value) -> bool {
    ["path", "file_path", "file", "package", "crate"]
        .iter()
        .any(|key| {
            args.get(key)
                .and_then(serde_json::Value::as_str)
                .is_some_and(|path| !path.trim().is_empty())
        })
}

#[cfg(test)]
mod budget_tests;

#[cfg(test)]
mod tests {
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

    #[tokio::test(start_paused = true)]
    async fn multi_candidate_shared_budget_returns_partial_result_when_expired() {
        super::reference_deadline_tests::run().await;
    }
}

#[cfg(test)]
#[path = "batch_reference_tests.rs"]
mod reference_deadline_tests;
