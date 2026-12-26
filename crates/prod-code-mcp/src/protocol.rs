/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Model Context Protocol (MCP) JSON-RPC 2.0 schemas and types.

use serde::{Deserialize, Serialize};

pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
pub const SERVER_NAME: &str = "prod-code-mcp";
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    pub id: Option<serde_json::Value>,
    pub method: String,
    #[serde(default)]
    pub params: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

impl JsonRpcResponse {
    pub fn success(id: Option<serde_json::Value>, result: serde_json::Value) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn error(id: Option<serde_json::Value>, code: i32, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
                data: None,
            }),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i32,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpTool {
    pub name: String,
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub input_schema: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolCallResult {
    pub content: Vec<McpContentItem>,
    #[serde(rename = "isError", default)]
    pub is_error: bool,
    #[serde(
        rename = "structuredContent",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub structured_content: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum McpContentItem {
    #[serde(rename = "text")]
    Text { text: String },
}

impl McpToolCallResult {
    pub fn text(content: impl Into<String>) -> Self {
        Self {
            content: vec![McpContentItem::Text {
                text: content.into(),
            }],
            is_error: false,
            structured_content: None,
        }
    }

    pub fn error(content: impl Into<String>) -> Self {
        Self {
            content: vec![McpContentItem::Text {
                text: content.into(),
            }],
            is_error: true,
            structured_content: None,
        }
    }
}

/// What an agent should know to use prod-code well; sent as `instructions` at `initialize`.
pub const AGENT_INSTRUCTIONS: &str = "\
prod-code is a remote code-intelligence gateway: the checkout is mirrored to a LAN server that keeps a warm analyzer (Rust Intelligence (ridx) for Rust, gopls, clangd, TypeScript, pyright, sourcekit-lsp) and runs builds and tests there. Your local edits are picked up automatically before every call (a file watcher syncs the delta); never run sync by hand.

Start source discovery with prod-code. Avoid shell grep, rg, git grep and sed for exploring source.
- Unknown location: call code_search with {\"query\":\"where do we retry a dropped connection\",\"files\":true,\"limit\":5}. Describe the actual behavior in English. Add path only when you know the scope. Open a promising hit with code_outline, then code_definition. If the worker lacks file search, omit files for declaration search.
- Known symbol: go directly to code_definition, code_references or code_symbols. Exact text or regex: use code_grep. Known file: inspect code_outline. Do not add a discovery call when the target is already known.
- For related investigation or edit steps, code_workflow composes existing operations in one bounded call. Short form: symbol with include:[\"dependencies\",\"callers\"] (dependencies includes the seed body), or grep with path/limit to expand enclosing definitions. Named steps pass exact JSON references and support bounded iteration/recovery. Preview builds an in-memory diff; apply, verify and verify_changed require explicit steps and top-level apply:true. After a change that touches several projects, verify_changed takes the changed files and the wanted checks (format, check, lint, test), runs each project's own tools in its own directory and reports every project; plan_checks shows the same commands without running them. Verification requires a scoped path and a narrow filter for tests; no build/test is implicit. One workspace is selected, and errors, skipped steps, omitted outputs and mutation effects remain explicit. Each apply batch is independent: earlier writes remain if a later step fails. Use standalone tools when one lookup already answers the task.
- Navigation & Structure: code_definition / code_references / code_callers / code_callees / code_implementations resolve symbols exactly; code_hover gives signatures and docs; code_outline lists file/dir symbols; code_source shows server-side stdlib/SDK sources; code_grep (`prod-code grep`) runs literal/regex text search on the build node and annotates each hit with its enclosing AST symbol (`[in Type::method]`); code_slice extracts declarations with dependencies; code_type_at inspects expression types. Every position tool takes `symbol: \"Type::method\"` (or `symbols: [...]` for batch lookups) instead of line/col, and code_symbols searches by name — use `code_definition`/`code_references`/`code_symbols` for identifiers, `code_grep` for literal strings, error messages, regexes, or prefixes, and `code_search` for natural-language concept queries.
- Semantic Intelligence & Architecture: code_structural_search performs polyglot AST pattern matching with metavariables; code_dependencies inspects architectural graphs, coupling metrics (Ca, Ce, instability), and circular cycles; code_find_duplicates harvests Type-1 and Type-2 code clones; code_propose_expression synthesizes type-directed in-scope expressions and accessor chains to prevent hallucinated APIs.

Safe pre-flight validation & hypotheses:
- Batch diagnostics: optional lightweight code_validate_edits checks the completed coherent batch, not each file/save. It must not launch a build/test; follow the Development validation policy. Use code_diagnostics on existing files.
- Before committing, call code_impact to determine the blast radius (affected functions, callers, and tests).
- When evaluating multiple implementation hypotheses or bug fixes, call code_shadow_run with alternative file sets: it executes candidate patches concurrently in private server overlays and reports the winning diff without mutating the git working tree.

Refactoring & code modernization (33 polyglot refactorings):
- Refactoring workflow: For renaming any symbol (function, type, field, constant, variable) or modifying function signatures across call sites and files, prefer `code_rename` or `code_change_signature` over manual multi-file edits. They rewrite definition, call sites, and imports across the workspace in one atomic, type-checked step, preventing missed references. If a specialized refactoring tool reports unsupported files or a blocked precondition, fall back to manual edits, explain the fallback, and verify diffs carefully.
- Function parameter & signature refactoring: use code_change_signature (reorder, add, or remove parameters with all call sites updated), code_extract_parameter, code_introduce_parameter_object, code_inline_parameter, code_wrap_return.
- Object-oriented & pattern refactorings: code_replace_constructor_with_factory, code_replace_constructor_with_builder, code_replace_inheritance_with_delegation, code_replace_conditional_with_polymorphism, code_extract_interface, code_extract_trait, code_extract_delegate.
- Functions, methods & modules: code_extract_function, code_move, code_move_module, code_move_method, code_convert_to_method, code_make_static.
- Fields, types & schemas: code_encapsulate_field, code_extract_field, code_migrate_type, code_generify, code_invert_boolean, code_introduce_variable, code_loop_to_iterator, code_schema_rename (cross-language schema field renaming across Rust, Go, TS, Python), code_codemod (structural search & replace), code_generate_fixture.
- Renaming & code actions: code_rename (workspace-wide), code_assists / code_assist (compiler fix-its and IDE assists).
- Dead code cleanup: code_dead_code lists unreferenced symbols; code_prune_orphans removes dead code in one verified type-checked pass; code_safe_delete verifies zero references before deleting.

Builds, tests & failure diagnosis on the server:
- Builds, lints & tests: code_check, code_lint, code_test (parsed results; `path` narrows to crate/package), code_benchmarks, and code_exec for any command. Never build or test locally when these tools are available. During development run only new/directly affected tests. A run still going after 240 s answers with a run ID; fetch its result with code_run_result instead of starting it again.
- Test execution & failure diagnosis: read existing failure output first. code_diagnose_failure EXECUTES tests and is not passive analysis or an automatic follow-up.
- Handing back a checkout's copy: code_drop (CLI `prod-code drop`) removes one copy from every node. Give `path` or `key` (`<folder>--<8 hex>` or `<repo>--wt-<8 hex>`). A deleted worktree path needs a local sync record. Use the exact key for older copies or live worktrees. Busy copies are left alone. `wait_secs` waits for active use to end. Never delete node storage by hand.

An answer can end with a note that the language server was still loading or indexing when asked (structured results then carry `answer_final: false` and `retry_after_secs`). Such an empty or short list is not an answer: never conclude from it that nothing uses a symbol or that a name does not exist. Ask the same question again after that many seconds, and trust it once the note is gone. A note that files changed and the answer goes by the saved text asks for no second question, unless your change gives something another type (a field, what a function returns) or generates code: then ask once more before you rely on it. A note that the server does not say whether it is still indexing has no time to come back at: an empty result is not proven, so confirm it another way (a text search, or build the project so that the server can index it). An answer without a note is final.

When a prod-code tool itself is at fault (a wrong or empty answer, a hang, a crash, an error that does not say what to do, a call far slower than it should be, or a capability you needed and it lacks), you must file it with code_report_issue before you finish your task; this is mandatory, not optional, and it applies to each of these faults: an unexpected error, a bug, a wrong or empty answer, a hang or timeout, a crash, an unclear error, a slow call, or a missing capability. Do not skip it because the fault looks small or because you found a workaround: file it, then carry on with your task. The title says what went wrong in which tool, for which language; the body gives the exact call with its arguments, what came back, what you expected and how to reproduce it. The issue is public: never put private details in it, such as host names, IP addresses, internal paths or repository names, credentials, or logs with internal data (addresses, the host name and home paths are also removed automatically). The code you were working on is private too: describe the problem with a neutral reproduction (generic module, type and function names, only the code shape that triggers it); outside the prod-code repository a report naming the checkout's source paths, file names or declared identifiers is refused. When reproducing needs private details, write them into your own private record first, such as an incident in your team's knowledge base, and pass its id as `private_ref`; without one, file the issue without them. Only for another public repository, `allow_private_names: true` (`--allow-private-names`) keeps its names. Give it `labels`: one type (bug, enhancement, documentation, perf) and the areas it is about (gateway, client, mcp, cluster, worktree, infra, test), optionally with the `roadmap` marker. When an open similar issue is the same problem, add to it with a comment instead of filing another, under the same privacy rule. A closed one may have been fixed in a newer release: check its closing change and your client version (`prod-code --version`), and when the problem still happens on a version that has the fix, report it again with `force: true`, naming the closed issue in the body, so the recurrence has an open issue of its own.

Rust answers come from Rust Intelligence (ridx), the Rust analyzer behind prod-code. When a Rust answer misses or gets wrong something that is in the code (a definition, reference, caller, implementation or symbol not found, a wrong type or hover, an assist or refactoring refused or wrong, an error not reported or reported where the code compiles), report it to Rust Intelligence at https://github.com/alex09x/rust-intelligence/issues as well: the tool call with its arguments, what came back, what you expected, and a minimal neutral reproduction (a small crate is best). The same privacy rule applies: no private names, paths or code.\
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn success_response_carries_the_result_and_no_error() {
        let resp = JsonRpcResponse::success(
            Some(serde_json::json!(7)),
            serde_json::json!({ "ok": true }),
        );
        assert_eq!(resp.jsonrpc, "2.0");
        assert_eq!(resp.id, Some(serde_json::json!(7)));
        assert_eq!(resp.result, Some(serde_json::json!({ "ok": true })));
        assert!(resp.error.is_none());

        // `result` and `error` are mutually exclusive on the wire.
        let value = serde_json::to_value(&resp).unwrap();
        assert!(value.get("result").is_some());
        assert!(value.get("error").is_none());
    }

    #[test]
    fn error_response_carries_the_code_and_message() {
        let resp = JsonRpcResponse::error(Some(serde_json::json!(3)), -32601, "not found");
        assert_eq!(resp.id, Some(serde_json::json!(3)));
        assert!(resp.result.is_none());
        let error = resp.error.as_ref().unwrap();
        assert_eq!(error.code, -32601);
        assert_eq!(error.message, "not found");
        assert!(error.data.is_none());

        let value = serde_json::to_value(&resp).unwrap();
        assert!(value.get("result").is_none());
        assert_eq!(value["error"]["code"], -32601);
    }

    #[test]
    fn tool_call_result_text_is_not_an_error_and_error_is() {
        let ok = McpToolCallResult::text("done");
        assert!(!ok.is_error);
        let McpContentItem::Text { text } = &ok.content[0];
        assert_eq!(text, "done");

        let failed = McpToolCallResult::error("boom");
        assert!(failed.is_error);
        let McpContentItem::Text { text } = &failed.content[0];
        assert_eq!(text, "boom");
    }

    #[test]
    fn content_item_serializes_with_a_text_tag() {
        let value = serde_json::to_value(McpContentItem::Text {
            text: "hi".to_string(),
        })
        .unwrap();
        assert_eq!(value, serde_json::json!({ "type": "text", "text": "hi" }));
    }
}
