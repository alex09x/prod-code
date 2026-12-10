/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use crate::protocol::McpTool;

pub fn utility_tools() -> Vec<McpTool> {
    vec![
        McpTool {
            name: "code_pull".to_string(),
            description: "Retrieve checkout files, including ignored compiled artifacts, from the node used by the last code_exec, or list one directory read-only with list=true. Preserves executable permissions. Transfers large files in bounded chunks without loading an analyzer. The result names the actual node and checkout copy. Use remote to override the last exec node; paths outside this checkout's copy are refused.".to_string(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "files": { "type": "array", "items": { "type": "string" }, "minItems": 1, "description": "Checkout paths, e.g. target/release/my-program" },
                    "remote": { "type": "string", "description": "Optional execution node address (HOST:PORT), as printed by code_exec" },
                    "list": { "type": "boolean", "description": "List one remote artifact directory without syncing or writing local files; results are bounded and may be incomplete." }
                },
                "required": ["files"]
            }),
        },
        McpTool {
            name: "code_report_issue".to_string(),
            description: "Report a bug in prod-code ITSELF (not in the code you are working on) as a GitHub issue in alex09x/prod-code: a wrong or empty answer from a code_* tool, a hang, a crash, an unclear error, or a missing capability. A prod-code fault must be filed with this tool before you finish your task; it is mandatory, not optional. Give a searchable `title` and a `body` with a neutral tool call or command, its output, what you expected, and how to reproduce it. The issue is PUBLIC: outside the checkout whose origin is github.com/alex09x/prod-code, titles and bodies naming the checkout's tracked source paths, file names or declared identifiers are refused, dry runs included. Describe the problem with a neutral reproduction (generic module, type and function names, only the code shape that triggers it); file private details in the private incident store and pass its key as `private_ref`. Only for another public repository, explicitly set `allow_private_names: true` to keep checkout names. LAN addresses, the host name and home-directory paths are removed, and client and node versions are added. Similar issues, open or closed, are listed first and nothing is filed unless `force: true`; use the same privacy rule for comments on an existing issue. Pass `labels`: one type (bug, enhancement, documentation, perf; bug when none is given) and the areas (gateway, client, mcp, cluster, worktree, infra, test), optionally with the `roadmap` marker. `dry_run: true` shows an allowed issue without filing it."
                .to_string(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "What went wrong, where: e.g. `code_references returns nothing for a Go struct field`" },
                    "body": { "type": "string", "description": "Neutral reproduction, output and expected behavior; checkout source paths and declared names are refused outside prod-code unless explicitly allowed for another public repository" },
                    "private_ref": { "type": "string", "description": "Id of a private record of details that cannot be public (hosts, addresses, internal paths or logs), kept by you elsewhere; the issue names it instead of the details" },
                    "labels": { "type": "array", "items": { "type": "string" }, "description": "One type (bug, enhancement, documentation, perf; bug when none is given) and the areas it is about (gateway: the server daemon and its engines, client: the CLI and sync, mcp: the MCP tools, cluster: placement across nodes, worktree: worktree copies, infra: node setup and deploys, test: tests and coverage), optionally with the roadmap marker" },
                    "force": { "type": "boolean", "description": "File even when similar issues exist" },
                    "allow_private_names": { "type": "boolean", "default": false, "description": "Explicit override for another PUBLIC repository: permit its tracked source paths, filenames, stems and declared identifiers. Does not disable address, host or home-path scrubbing" },
                    "dry_run": { "type": "boolean", "description": "Show the scrubbed issue without filing it" }
                },
                "required": ["title", "body"]
            }),
        },
        McpTool {
            name: "code_drop".to_string(),
            description: "Hand back this checkout's copy on every node of the cluster: removes `<folder>--<hash>` with its `target/`, indexes and metadata from each node's storage, and reports one line per node (removed with bytes freed, no such copy, busy, unreachable, or does not support drop). Works when the local folder is already deleted: the copy is named from the nearest existing parent's canonical path plus the rest. With no arguments it drops the configured checkout's copy. A copy still used by a session or a running command answers busy and nothing is removed; `wait_secs` waits that long for it first. Git worktree copies (`<folder>--wt-*`) are never touched. Nothing is synced or placed first, and a node that never held the copy gets none.".to_string(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Checkout path whose copy to drop; it may no longer exist. Not with `key`." },
                    "key": { "type": "string", "description": "A copy name as it is on the nodes: `<folder>--<8 hex digits>`. Not with `path`." },
                    "wait_secs": { "type": "integer", "minimum": 0, "description": "Wait up to this many seconds for a running session or command to end before answering busy (default 0: busy at once)" }
                }
            }),
        },
        McpTool {
            name: "code_status".to_string(),
            description: "Check remote prod-code gateway health, memory RSS, active engines, loaded workspaces, and network RTT."
                .to_string(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {}
            }),
        },
        McpTool {
            name: "code_sync".to_string(),
            description: "Push local modified workspace files to the remote server over 10G LAN for immediate compilation and analysis."
                .to_string(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Optional specific subfolder or file to sync. Defaults to entire workspace root."
                    }
                }
            }),
        },
        McpTool {
            name: "code_dependencies".to_string(),
            description: "Analyze architectural dependencies, calculate afferent (Ca) and efferent (Ce) coupling metrics, instability index (Ce / (Ca + Ce)), and detect circular dependency cycles (e.g. A -> B -> C -> A) using Tarjan's algorithm. Supports `scope: \"crates\"` (Cargo / Go module manifests) and `scope: \"modules\"` (Rust, Go, Python, TS/JS imports)."
                .to_string(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "scope": {
                        "type": "string",
                        "enum": ["crates", "modules"],
                        "description": "Granularity: 'crates' (default, workspace crates/packages) or 'modules' (source file module imports)"
                    },
                    "path": {
                        "type": "string",
                        "description": "Optional subdirectory to narrow the dependency analysis scope"
                    }
                }
            }),
        },
        McpTool {
            name: "code_find_duplicates".to_string(),
            description: "Scan workspace source files for code duplications and copy-paste clones. Detects Type-1 (exact token clones) and Type-2 (parameterized clones with renamed variables/differing literals), grouping occurrences and generating recommendations to fold into shared functions."
                .to_string(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "min_lines": {
                        "type": "integer",
                        "description": "Minimum consecutive duplicated lines to report (default 6)"
                    },
                    "parameterized": {
                        "type": "boolean",
                        "description": "Detect Type-2 parameterized clones where identifier names and literals vary (default true)"
                    },
                    "max_groups": {
                        "type": "integer",
                        "description": "Maximum number of clone groups to return (default 20)"
                    },
                    "path": {
                        "type": "string",
                        "description": "Optional directory path to narrow the clone search"
                    }
                }
            }),
        },
        McpTool {
            name: "code_structural_search".to_string(),
            description: "Polyglot Structural AST Pattern Search across Rust, Go, TypeScript/JS, Python, C/C++, and Swift. Matches syntax trees regardless of formatting, whitespace, or variable names using metavariables (`$name`), returning exact match locations and bound expression snippets."
                .to_string(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "pattern": {
                        "type": "string",
                        "description": "Structural AST pattern with metavariables, e.g. `$a.unwrap()`, `errors.Wrap($err, $msg)`, or `if ($x == nil) { return $y }`"
                    },
                    "path": {
                        "type": "string",
                        "description": "Optional file or directory path to search within"
                    }
                },
                "required": ["pattern"]
            }),
        },
        McpTool {
            name: "code_propose_expression".to_string(),
            description: "Type-Directed Expression Synthesis: synthesizes valid in-scope expressions, borrow/deref conversions, String conversions, and 1-2 hop accessor chains that evaluate to a requested target type (e.g. `AccountId`, `String`, `Option<T>`), ranked by confidence to prevent hallucinated API calls."
                .to_string(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Source file path"
                    },
                    "line": {
                        "type": "integer",
                        "description": "1-based line number where the expression is needed"
                    },
                    "target_type": {
                        "type": "string",
                        "description": "The expected target type to synthesize, e.g. 'String', '&str', 'u64', 'Option<T>'"
                    }
                },
                "required": ["path", "line", "target_type"]
            }),
        },
    ]
}
