/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `code_diagnostics` and `code_validate_edit` select a sibling worktree like the other tools.

use super::fixture::{DivergentWorktrees, dual_worktree_gateway};
use super::*;

/// Mimics an analyzer: the report depends on the text of the file the URI names, so it
/// differs between the worktrees only because their `src/lib.rs` files differ.
pub(super) fn diagnostics_from_file_content(params: &serde_json::Value) -> serde_json::Value {
    let text = params
        .pointer("/textDocument/uri")
        .and_then(|uri| uri.as_str())
        .and_then(|uri| url::Url::parse(uri).ok())
        .and_then(|uri| uri.to_file_path().ok())
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    match text.lines().position(|l| l.contains("sibling_only_fn")) {
        Some(line) => answers::error_at(line as u32 + 1, 8, "E0425", "sibling_only_fn is stale"),
        None => answers::no_diagnostics(),
    }
}

async fn sibling_only_error_gateway(trees: &DivergentWorktrees) -> SocketAddr {
    dual_worktree_gateway(trees.primary.clone(), trees.sibling.clone())
        .await
        .0
}

#[test]
fn catalog_advertises_workspace_for_diagnostics_and_validate_edit() {
    let advertised = prod_code_mcp::tools::list_tools();
    for name in ["code_diagnostics", "code_validate_edit"] {
        let tool = advertised.iter().find(|t| t.name == name).unwrap();
        assert_eq!(
            tool.input_schema["properties"]["workspace"]["type"], "string",
            "{name} must advertise a string workspace selector"
        );
        assert!(
            tool.description.contains("absolute"),
            "{name} must say that an absolute path in a sibling worktree selects it"
        );
    }
}

#[tokio::test]
async fn diagnostics_with_workspace_reads_the_sibling_worktree_file() {
    let trees = DivergentWorktrees::create();
    let remote = sibling_only_error_gateway(&trees).await;
    let sibling = trees.sibling.to_string_lossy().into_owned();

    let default = execute_tool(
        remote,
        &trees.ws.root(),
        "code_diagnostics",
        serde_json::json!({ "path": "src/lib.rs" }),
    )
    .await
    .expect("default diagnostics run");
    assert!(!default.is_error, "{}", text_of(&default));

    let selected = execute_tool(
        remote,
        &trees.ws.root(),
        "code_diagnostics",
        serde_json::json!({ "workspace": sibling, "path": "src/lib.rs" }),
    )
    .await
    .expect("sibling diagnostics run");
    let text = text_of(&selected);
    assert!(selected.is_error, "{text}");
    assert!(text.contains("E0425"), "{text}");

    let validated = execute_tool(
        remote,
        &trees.ws.root(),
        "code_validate_edit",
        serde_json::json!({
            "workspace": sibling,
            "path": "src/lib.rs",
            "new_text": "pub fn b() {}\n"
        }),
    )
    .await
    .expect("sibling validation runs");
    assert!(validated.is_error, "{}", text_of(&validated));
    assert!(
        std::fs::read_to_string(trees.sibling.join("src/lib.rs"))
            .unwrap()
            .contains("sibling_only_fn"),
        "validation writes nothing"
    );
    trees.cleanup();
}

#[tokio::test]
async fn diagnostics_absolute_path_in_a_sibling_selects_that_worktree() {
    let trees = DivergentWorktrees::create();
    let remote = sibling_only_error_gateway(&trees).await;
    let absolute = trees
        .sibling
        .join("src/lib.rs")
        .to_string_lossy()
        .into_owned();

    let result = execute_tool(
        remote,
        &trees.ws.root(),
        "code_diagnostics",
        serde_json::json!({ "path": absolute }),
    )
    .await
    .expect("absolute sibling path runs");
    let text = text_of(&result);
    assert!(result.is_error && text.contains("E0425"), "{text}");

    let primary_abs = trees
        .primary
        .join("src/lib.rs")
        .to_string_lossy()
        .into_owned();
    let result = execute_tool(
        remote,
        &trees.ws.root(),
        "code_diagnostics",
        serde_json::json!({ "path": primary_abs }),
    )
    .await
    .expect("absolute primary path runs");
    assert!(!result.is_error, "{}", text_of(&result));
    trees.cleanup();
}
