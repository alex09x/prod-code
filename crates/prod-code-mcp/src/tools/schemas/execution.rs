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

pub fn execution_tools() -> Vec<McpTool> {
    vec![
        McpTool {
            name: "code_exec".to_string(),
            description: "Run a build, test, lint or format command on the remote gateway inside this workspace's server copy (warm per-worktree caches, 32-core server). The checkout is synced first; files the command changes (formatters, generators, lockfiles) are written back. Returns the exit code and the tail of the combined output. Pass `workspace` to target another Git worktree of this repository."
                .to_string(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "argv": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Command and arguments, e.g. [\"mitts\", \"test\", \"-p\", \"my-crate\"] (or pass `command`)"
                    },
                    "command": {
                        "type": "string",
                        "description": "Alias for argv: a shell command string run via `sh -c <command>` (or an array of strings)"
                    },
                    "timeout_secs": {
                        "type": "integer",
                        "description": "Kill the command after this many seconds (default 3600)"
                    },
                    "cwd": {
                        "type": "string",
                        "description": "Directory inside the workspace to run in (relative to the workspace root); default: the root"
                    },
                    "tail_bytes": {
                        "type": "integer",
                        "description": "How much of the output tail to return (default 16384)"
                    },
                    "env": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Environment variables for the command, e.g. {\"RUST_BACKTRACE\": \"1\"}" },
                    "workspace": { "type": "string", "description": "Absolute path to another Git worktree of this repository; runs in and syncs that checkout. Defaults to the MCP server's configured workspace." },
                    "detach_after_secs": { "type": "integer", "description": "Answer with a run ID if the command is still running after this many seconds (default 240, under the few minutes an MCP client allows one call); 0 waits for the end. Also for code_test, code_check, code_lint, code_benchmarks and code_coverage." }
                }
            }),
        },
        McpTool {
            name: "code_run_result".to_string(),
            description: "The result of a long command run (code_exec, code_test, code_check, code_lint, code_benchmarks, code_coverage) that answered with a run ID because it was still running after its detach window. Returns the run's result once it has finished, as the original call would have; otherwise says it is still running. Each call waits up to `wait_secs`."
                .to_string(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "run": { "type": "string", "description": "The run ID the long call answered with, e.g. `run-3`" },
                    "wait_secs": { "type": "integer", "description": "How long to wait for the result (default and at most 240)" }
                },
                "required": ["run"]
            }),
        },
        McpTool {
            name: "code_coverage".to_string(),
            description: "Run Rust coverage on the remote build node using a Rust toolchain that has the matching llvm-tools-preview component: `mitts llvm-cov` by default, `cargo llvm-cov` when `prod-code.toml` sets `[rust] runner = \"cargo\"`. Defaults to the runner's package selection, `--lib --summary-only` under Mitts (`--no-report --lib` under Cargo), and toolchain 1.97.1. An argument Mitts does not take (`--no-report`) is refused with a hint, not run with Cargo. Set package to select one crate or workspace: true to cover the workspace. No command runs on the local machine."
                .to_string(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "package": { "type": "string", "description": "Package to cover; omit to use the runner's default package selection, or when workspace is true" },
                    "workspace": { "type": "boolean", "description": "Cover the whole Cargo workspace instead of one package (default false)" },
                    "args": { "type": "array", "items": { "type": "string" }, "description": "Additional `mitts llvm-cov` arguments (default: --lib --summary-only), or `cargo llvm-cov` arguments under `[rust] runner = \"cargo\"` (default: --no-report --lib)" },
                    "toolchain": { "type": "string", "description": "Rust toolchain with llvm-tools-preview installed (default: 1.97.1)" },
                    "timeout_secs": { "type": "integer", "description": "Kill after this many seconds (default 3600)" },
                    "tail_bytes": { "type": "integer", "description": "How much of the output tail to return (default 16384)" }
                }
            }),
        },
        McpTool {
            name: "code_check".to_string(),
            description: "Compile-check the whole workspace on the remote gateway (Rust: `mitts check` by default, `cargo check` with `[rust] runner = \"cargo\"`; go build) and return structured compiler errors and warnings with file:line:col. Nothing runs on the local machine. `fix: true` (Rust) applies every fix the compiler marks machine-applicable to the checkout in one edit, then checks again and reports what was fixed, what was skipped and why, and what is left. The project's `prod-code.toml` decides the command: Rust runs with Mitts unless `[rust] runner = \"cargo\"` selects Cargo (a missing `mitts` or an argument Mitts cannot take is an error with a hint, not a fallback), `[rust] toolchain` pins the toolchain, and `[commands.<language>] check = [\"argv\", ...]` replaces the planned command. With no `[rust] runner` key, a Rust workspace whose root CI workflows run `mitts test|check|clippy|build` or whose root AGENTS.md or CLAUDE.md requires Mitts is refused with guidance (set `[rust] runner = \"mitts\"`, or `\"cargo\"` to keep Cargo, in `prod-code.toml`, or use `code_exec`) rather than planned as Cargo."
                .to_string(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "env": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Environment variables for the command, e.g. {\"RUST_BACKTRACE\": \"1\"}" },
                    "timeout_secs": { "type": "integer", "description": "Kill after this many seconds (default 3600)" },
                    "fix": { "type": "boolean", "description": "Rust: apply the compiler's machine-applicable fixes, then check again (default false)" },
                    "path": { "type": "string", "description": "Narrow the run: a file or directory inside the project (runs only its Cargo crate / Go package tree / pytest path), a crate name (`prod-code-gateway`), or a nested project of another language (a SwiftPM package in a Rust repo)" }
                }
            }),
        },
        McpTool {
            name: "code_lint".to_string(),
            description: "Lint the whole workspace on the remote gateway (Rust: `mitts clippy` by default, `cargo clippy` with `[rust] runner = \"cargo\"`, -D warnings; golangci-lint, or go vet on a node without it; ruff; eslint / biome; clang-tidy) and return structured findings with file:line:col. `fix: true` (Rust) applies every fix clippy and rustc mark machine-applicable, then lints again. The project's `prod-code.toml` decides the command: Rust runs with Mitts unless `[rust] runner = \"cargo\"` selects Cargo (a missing `mitts` or an argument Mitts cannot take is an error with a hint, not a fallback), `[rust] toolchain` pins the toolchain, and `[commands.<language>] lint = [\"argv\", ...]` replaces the planned command. With no `[rust] runner` key, a Rust workspace whose root CI workflows run `mitts test|check|clippy|build` or whose root AGENTS.md or CLAUDE.md requires Mitts is refused with guidance (set `[rust] runner = \"mitts\"`, or `\"cargo\"` to keep Cargo, in `prod-code.toml`, or use `code_exec`) rather than planned as Cargo."
                .to_string(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "env": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Environment variables for the command, e.g. {\"RUST_BACKTRACE\": \"1\"}" },
                    "timeout_secs": { "type": "integer", "description": "Kill after this many seconds (default 3600)" },
                    "fix": { "type": "boolean", "description": "Apply the fixes, then lint again (default false): Rust takes clippy's machine-applicable suggestions; Python, TypeScript and C++ run the linter's own fix mode (`ruff check --fix`, `eslint --fix` / `biome lint --write`, `clang-tidy -fix`) on the node and bring the rewritten files back; Go runs `golangci-lint run --fix` when the project has a golangci config, and has no fix mode otherwise" },
                    "path": { "type": "string", "description": "Narrow the run: a file or directory inside the project (runs only its Cargo crate / Go package tree / pytest path), a crate name (`prod-code-gateway`), or a nested project of another language (a SwiftPM package in a Rust repo)" }
                }
            }),
        },
        McpTool {
            name: "code_benchmarks".to_string(),
            description: "Run the project's benchmarks on the remote gateway (Rust: `mitts bench` by default, `cargo bench` with `[rust] runner = \"cargo\"` in `prod-code.toml`; go test -bench) and return each result parsed: name, estimate and range (criterion's interval, libtest's +/-, Go's ns/op). `filter` selects benchmarks by name. A missing `mitts` or an argument Mitts cannot take is an error with a hint, not a fallback to Cargo."
                .to_string(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "filter": { "type": "string", "description": "Benchmark name filter (`mitts bench NAME` / `cargo bench FILTER` / go test -bench PATTERN)" },
                    "env": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Environment variables for the command, e.g. {\"RUST_BACKTRACE\": \"1\"}" },
                    "timeout_secs": { "type": "integer", "description": "Kill after this many seconds (default 3600)" },
                    "path": { "type": "string", "description": "Narrow the run to a crate, package or nested project, as for code_test" }
                }
            }),
        },
        McpTool {
            name: "code_test".to_string(),
            description: "Run tests on the remote gateway (Rust: `mitts test` by default, `cargo test` with `[rust] runner = \"cargo\"`; go test -json / pytest / vitest / …), optionally filtered by test name, and return pass/fail counts plus the output of each failed test. `path` narrows the run to the Cargo crate, Go package tree or pytest directory/file containing it. A filtered Rust run matching zero tests returns an error. Pass `workspace` to target another Git worktree of this repository. The project's `prod-code.toml` decides the command: Rust runs with Mitts unless `[rust] runner = \"cargo\"` selects Cargo (a missing `mitts` or an argument Mitts cannot take is an error with a hint, not a fallback), `[rust] toolchain` pins the toolchain, and `[commands.<language>] test = [\"argv\", \"{filter}\"]` replaces the planned command. With no `[rust] runner` key, a Rust workspace whose root CI workflows run `mitts test|check|clippy|build` or whose root AGENTS.md or CLAUDE.md requires Mitts is refused with guidance (set `[rust] runner = \"mitts\"`, or `\"cargo\"` to keep Cargo, in `prod-code.toml`, or use `code_exec`) rather than planned as Cargo."
                .to_string(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "filter": { "type": "string", "description": "Test name filter (`mitts test NAME` / `cargo test TESTNAME` / go test -run)" },
                    "env": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Environment variables for the command, e.g. {\"RUST_BACKTRACE\": \"1\"}" },
                    "timeout_secs": { "type": "integer", "description": "Kill after this many seconds (default 3600)" },
                    "path": { "type": "string", "description": "Narrow the run: a file or directory inside the project (runs only its Cargo crate / Go package tree / pytest path), a crate name (`prod-code-gateway`), or a nested project. A Rust integration-test file selects its target; another Rust file selects its Cargo package. Unsupported or ambiguous integration-test files are refused rather than widened to the workspace." },
                    "workspace": { "type": "string", "description": "Absolute path to another Git worktree of this repository; runs and syncs tests from that checkout. Defaults to the MCP server's configured workspace." }
                }
            }),
        },
        McpTool {
            name: "code_assists".to_string(),
            description: "List the code actions the remote analyzer offers at a 1-based position or selection: inline, extract function/variable/constant, introduce parameter, generate impl/getters, convert/rewrite forms, quick fixes. Each entry has an id (and optional subtype) for code_assist."
                .to_string(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path (relative to workspace or absolute)" },
                    "line": { "type": "integer", "description": "1-based line" },
                    "character": { "type": "integer", "description": "1-based column" },
                    "end_line": { "type": "integer", "description": "1-based end line of a selection (optional)" },
                    "end_character": { "type": "integer", "description": "1-based end column of a selection (optional)" }
                },
                "required": ["path", "line", "character"]
            }),
        },
        McpTool {
            name: "code_assist".to_string(),
            description: "Apply one code action from code_assists (by id, optional subtype) at the same position or selection; the resulting edits are written into the checkout and the changed paths reported."
                .to_string(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path (relative to workspace or absolute)" },
                    "line": { "type": "integer", "description": "1-based line" },
                    "character": { "type": "integer", "description": "1-based column" },
                    "id": { "type": "string", "description": "Assist id from code_assists, e.g. extract_function" },
                    "subtype": { "type": "integer", "description": "Assist subtype from code_assists when several share an id" },
                    "end_line": { "type": "integer", "description": "1-based end line of a selection (optional)" },
                    "end_character": { "type": "integer", "description": "1-based end column of a selection (optional)" }
                },
                "required": ["path", "line", "character", "id"]
            }),
        },
    ]
}
