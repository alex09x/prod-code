/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

pub const POSITION_ARGUMENTS: [&str; 4] = ["line", "character", "end_line", "end_character"];

pub const COMPILE_DESCRIPTION: &str = "Also run the project's check command (for Rust `mitts check` by \
     default, `cargo check` with `[rust] runner = \"cargo\"` in `prod-code.toml`; `go build`, `tsc`, ...) on the proposed text in a private shadow copy on the node, and report \
     the compiler's errors: the analyzer does not check everything the compiler does (rust-analyzer \
     runs no borrow checker, so a reference to a local, E0515, or a use after a move, E0382, passes \
     without it; nor does it report a private function of another crate, E0603). Slower: a build, \
     warm on the node";

/// Tools that accept `symbol` in place of `path`/`line`/`character`.
pub const SYMBOL_ADDRESSABLE: &[&str] = &[
    "code_slice",
    "code_change_signature",
    "code_move",
    "code_introduce_parameter_object",
    "code_migrate_type",
    "code_encapsulate_field",
    "code_wrap_return",
    "code_make_static",
    "code_convert_to_method",
    "code_invert_boolean",
    "code_generify",
    "code_definition",
    "code_references",
    "code_hover",
    "code_type_at",
    "code_callers",
    "code_callees",
    "code_implementations",
    "code_supertypes",
    "code_rename",
    "code_safe_delete",
    "code_assists",
    "code_assist",
    "code_replace_constructor_with_factory",
    "code_replace_constructor_with_builder",
    "code_replace_constructor",
    "code_pull_up",
    "code_push_down",
    "code_replace_inheritance_with_delegation",
    "code_replace_conditional_with_polymorphism",
    "code_extract_interface",
];

/// Tools that accept `workspace` to select the configured Git checkout root or a verified sibling
/// Git worktree sharing the same common Git directory (#1759).
pub const WORKSPACE_SELECTABLE: &[&str] = &[
    "code_source",
    "code_workflow",
    "code_test",
    "code_exec",
    "code_definition",
    "code_symbols",
    "code_outline",
    "code_grep",
    "code_references",
    "code_callers",
    "code_callees",
    "code_hover",
    "code_implementations",
    "code_supertypes",
    "code_type_at",
    "code_assists",
    // Diagnostics and validation read one checkout's file, so the caller must be able to say
    // which; an absolute path inside a sibling worktree selects it too.
    "code_diagnostics",
    "code_validate_edit",
    // The report is of one checkout's diff, so the caller must be able to say which (#1939).
    "code_impact",
];

/// The mutation catalog (#1811): the refactoring tools and `code_assist` accept the same
/// `workspace` selector. The selected root replaces the configured one before path validation,
/// locks, analyzer routing and the write; the selector itself is consumed there.
pub const WORKSPACE_SELECTABLE_MUTATIONS: &[&str] = &[
    "code_assist",
    "code_safe_delete",
    "code_rename",
    "code_schema_rename",
    "code_encapsulate_field",
    "code_migrate_type",
    "code_extract_field",
    "code_generify",
    "code_invert_boolean",
    "code_make_static",
    "code_convert_to_method",
    "code_inline_parameter",
    "code_extract_delegate",
    "code_extract_trait",
    "code_loop_to_iterator",
    "code_replace_constructor_with_factory",
    "code_replace_constructor_with_builder",
    "code_pull_up",
    "code_push_down",
    "code_replace_inheritance_with_delegation",
    "code_replace_conditional_with_polymorphism",
    "code_extract_interface",
    "code_extract_function",
    "code_introduce_variable",
    "code_wrap_return",
    "code_extract_parameter",
    "code_introduce_parameter_object",
    "code_move",
    "code_move_module",
    "code_move_method",
    "code_change_signature",
];

/// Whether `tool_name` advertises and accepts the string `workspace` selector.
pub fn is_workspace_selectable(tool_name: &str) -> bool {
    WORKSPACE_SELECTABLE.contains(&tool_name) || WORKSPACE_SELECTABLE_MUTATIONS.contains(&tool_name)
}

pub const WORKSPACE_SELECTOR_DESCRIPTION: &str = "Absolute path to the configured Git checkout \
     or a sibling Git worktree of this repository; defaults to the MCP server's configured \
     workspace.";

/// Symbol-addressable tools accept `symbol` instead of a position: advertise the property and
/// stop requiring path/line/character, otherwise a schema-validating client cannot use the
/// name-based form at all.
pub fn relax_position_schema(schema: &mut serde_json::Value) {
    if let Some(props) = schema.get_mut("properties").and_then(|p| p.as_object_mut()) {
        props.entry("symbol").or_insert_with(|| {
            serde_json::json!({
                "type": "string",
                "description": "Symbol name instead of path/line/character, optionally qualified (`Metrics::record`, `pkg.Func`, `Class.method`); resolved through the workspace symbol index. `path` may still be given to disambiguate."
            })
        });
        props.entry("symbols").or_insert_with(|| {
            serde_json::json!({
                "type": "array",
                "items": { "type": "string" },
                "description": "Batch symbol names (for read-only navigation tools such as `code_definition`, `code_references`, `code_hover`, `code_callers`): resolves and queries every listed symbol in one call sharing a single workspace sync and engine session. Individual symbol errors are reported inline without failing the batch."
            })
        });
        props.entry("max_candidates").or_insert_with(|| {
            serde_json::json!({
                "type": "integer",
                "description": "For read-only navigation tools: maximum number of tied symbol candidates to answer automatically when an unqualified `symbol` is ambiguous (default: 3; set to 1 for strict single-candidate resolution). Exact qualified names (`Type::name`) always return all overloads/members."
            })
        });
    }
    if let Some(required) = schema.get_mut("required").and_then(|r| r.as_array_mut()) {
        required.retain(|r| !matches!(r.as_str(), Some("path") | Some("line") | Some("character")));
    }
}
