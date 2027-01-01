/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Tests of the ridx declarations, status reading and safe-delete answers.

#[test]
fn gateway_extensions_require_the_advertised_method() {
    for (request, method) in [
        ("prodCode/modulePath", "ridx/modulePath"),
        ("prodCode/structuralReplace", "ridx/structuralReplace"),
    ] {
        assert_eq!(ridx_alias(&ridx(json!({})), request), None);
        let caps = ridx(json!({(method): 1}));
        assert_eq!(ridx_alias(&caps, request), Some(method));
    }
}

use super::*;
use serde_json::json;

fn ridx(methods: Value) -> Value {
    json!({"experimental": {"ridx": {"methods": methods, "requestOptions": {"minVersion": 1}}}})
}

/// #2101: only a loaded index answers while a rebuild runs; a root without one gives no
/// note, an idle current one needs none, and uses are never answered stale.
#[test]
fn a_loaded_index_answers_navigation_only_while_it_is_rebuilt() {
    let wait = std::time::Duration::from_secs(10);
    let root = |indexed: bool, building: bool| json!({"root": "/w", "indexed": indexed, "building": building});
    assert!(loaded_index_busy(&json!({"roots": [root(false, true)]}), wait).is_none());
    assert!(
        loaded_index_busy(
            &json!({"roots": [root(true, true), root(false, false)]}),
            wait
        )
        .is_none()
    );
    assert!(loaded_index_busy(&json!({"roots": [root(true, false)]}), wait).is_none());
    assert!(loaded_index_busy(&json!({"roots": []}), wait).is_none());
    let busy = loaded_index_busy(&json!({"roots": [root(true, true)]}), wait).unwrap();
    assert_eq!(busy.title, "rebuilding its index");
    assert_eq!(busy.for_ms, 10_000);
    assert_eq!(
        busy.message.as_deref(),
        Some("answered from the loaded index")
    );
    assert!(!busy.unreported);
    assert!(may_answer_from_loaded_index("textDocument/definition"));
    assert!(may_answer_from_loaded_index("workspace/symbol"));
    for method in [
        "textDocument/references",
        "textDocument/implementation",
        "callHierarchy/incomingCalls",
        "textDocument/rename",
        "ridx/safeDelete",
    ] {
        assert!(!may_answer_from_loaded_index(method), "{method}");
    }
}

#[test]
fn only_a_declared_min_version_option_is_used() {
    assert!(declares_min_version(&ridx(json!({"ridx/status": 1}))));
    for caps in [
        json!({}),
        json!({"experimental": {"ridx": {"methods": {"ridx/status": 1}}}}),
        json!({"experimental": {"ridx": {"requestOptions": {"minVersion": 0}}}}),
        json!({"experimental": {"other": {"requestOptions": {"minVersion": 1}}}}),
    ] {
        assert!(!declares_min_version(&caps), "{caps}");
    }
}

#[test]
fn compiler_pulls_need_their_own_declaration_besides_min_version() {
    // 0.3.10 and 0.3.11: minVersion gates on the index, not on the compile.
    assert!(!declares_compiler_pulls(&ridx(json!({"ridx/status": 1}))));
    assert!(declares_compiler_pulls(&ridx(
        json!({"ridx/status": 1, "textDocument/diagnostic": 1})
    )));
    let no_min_version =
        json!({"experimental": {"ridx": {"methods": {"textDocument/diagnostic": 1}}}});
    assert!(!declares_compiler_pulls(&no_min_version));
    assert!(is_ridx(&no_min_version) && !is_ridx(&json!({})));
}

/// ridx 0.6 refuses an item whose name stands in a target without an index, and names both.
#[test]
fn a_refusal_for_a_target_without_an_index_names_the_target_and_the_place() {
    let refused = safe_delete_outcome(&json!({ "result": {
        "refused": true,
        "reason": "notIndexed",
        "remainingUses": [{ "uri": "file:///w/b/src/lib.rs", "range": { "start": { "line": 16, "character": 4 }, "end": { "line": 16, "character": 15 } } }],
        "targets": [{ "package": "b", "target": "b", "kind": "lib", "tests": true, "reason": "dependency", "needs": ["a"] }],
    }}))
    .unwrap_err()
    .to_string();
    for part in [
        "not deleted (notIndexed)",
        "no data for the unit tests of `b` of b (a does not compile)",
        "file:///w/b/src/lib.rs:17:5",
    ] {
        assert!(refused.contains(part), "missing {part}: {refused}");
    }
}

#[test]
fn a_safe_delete_answer_is_an_edit_or_its_refusal_with_the_uses_left() {
    assert!(declares_safe_delete(&ridx(json!({"ridx/safeDelete": 1}))));
    assert!(!declares_safe_delete(&ridx(json!({"ridx/status": 1}))));
    assert!(!declares_fresh_safe_delete(&ridx(
        json!({"ridx/safeDelete": 1})
    )));
    assert!(declares_fresh_safe_delete(&ridx(
        json!({"ridx/safeDelete": 2})
    )));
    let building = json!({"roots": [{"root": "/w", "indexed": true, "building": true}]});
    assert_eq!(
        index_building(&building).as_deref(),
        Some("the ridx index of w is being rebuilt")
    );
    let idle = json!({"roots": [{"root": "/w", "indexed": true, "building": false}]});
    assert_eq!(index_building(&idle), None);
    let edit = json!({"changes": {"file:///w/src/util.rs": []}});
    assert_eq!(
        safe_delete_outcome(&json!({"result": {"edit": edit}})).unwrap(),
        edit
    );
    let used = json!({"result": {"refused": true, "reason": "used", "remainingUses": [
        {"uri": "file:///w/src/lib.rs", "range": {"start": {"line": 4, "character": 9},
                                                  "end": {"line": 4, "character": 15}}}]}});
    assert_eq!(
        format!("{}", safe_delete_outcome(&used).unwrap_err()),
        "not deleted (used): 1 use(s) left: file:///w/src/lib.rs:5:10"
    );
    let trait_item =
        json!({"result": {"refused": true, "reason": "traitItem", "remainingUses": []}});
    assert_eq!(
        format!("{}", safe_delete_outcome(&trait_item).unwrap_err()),
        "not deleted (traitItem)"
    );
    // 0.3.12: a use the index holds but cannot place keeps the item, with what to do.
    let unlocated =
        json!({"result": {"refused": true, "reason": "unlocatedUses", "remainingUses": []}});
    let text = format!("{}", safe_delete_outcome(&unlocated).unwrap_err());
    assert!(text.starts_with("not deleted (unlocatedUses): "), "{text}");
    assert!(text.contains("code_references"), "{text}");
    // A file beside the packages, which some of them compile by `#[path]`.
    let beside = json!({"result": {"refused": true, "reason": "readOnly", "remainingUses": []}});
    let text = format!("{}", safe_delete_outcome(&beside).unwrap_err());
    assert!(text.contains("the file is in no package"), "{text}");
    for odd in [
        json!({"result": {}}),
        json!({"result": null}),
        json!({"error": {"message": "x"}}),
    ] {
        assert!(safe_delete_outcome(&odd).is_err(), "{odd}");
    }
}

#[test]
fn rust_analyzer_extensions_go_to_the_declared_ridx_methods() {
    let caps = ridx(json!({"ridx/syntaxTree": 1, "ridx/expandMacro": 1}));
    assert_eq!(
        ridx_alias(&caps, "rust-analyzer/viewSyntaxTree"),
        Some("ridx/syntaxTree")
    );
    assert_eq!(
        ridx_alias(&caps, "rust-analyzer/expandMacro"),
        Some("ridx/expandMacro")
    );
    assert_eq!(ridx_alias(&caps, "textDocument/hover"), None);
    let undeclared = ridx(json!({"ridx/status": 1}));
    assert_eq!(
        ridx_alias(&undeclared, "rust-analyzer/viewSyntaxTree"),
        None
    );
}

#[test]
fn a_failed_or_missing_index_is_not_final() {
    let ok = json!({"roots": [{"root": "/w", "indexed": true, "error": null}]});
    assert_eq!(index_failure(&ok), None);
    let failed = json!({"roots": [{"root": "/w", "indexed": true, "error": "no driver"}]});
    assert_eq!(
        index_failure(&failed).as_deref(),
        Some("the ridx index of w failed: no driver")
    );
    // Not built and no build running: not a failure, and it says so (see tests_idle).
    let unbuilt = json!({"roots": [{"root": "/w", "indexed": false, "error": null}]});
    assert_eq!(index_failure(&unbuilt), None);
    let text = index_building(&unbuilt).unwrap();
    assert!(
        text.starts_with("the ridx index of w is not built and no build is running"),
        "{text}"
    );
    assert_eq!(index_failure(&json!({"roots": []})), None);
    assert!(index_building(&json!({"roots": []})).is_some());
    assert_eq!(index_building(&ok), None);
    assert!(index_failure(&json!({})).is_some());
}

/// ridx keeps the last finished run's `error` while a new run builds: that error belongs to a run
/// already being replaced, and is waited for. Refusing on it at once answered "is not asked" right
/// after an edit fixed the build.
///
/// The changes stay pending after a run that failed. The next one starts with the next change, so
/// waiting for it held every question up for as long as it could last.
#[test]
fn an_error_of_a_run_being_replaced_is_waited_for() {
    let status = |building: bool, pending: bool| {
        json!({"roots": [{ "root": "/w", "indexed": true, "building": building,
            "pendingChanges": pending,
            "error": "ridx index failed: error: mismatched types (output in /w/target/log)" }]})
    };
    let error = "error: mismatched types (output in target/log)";
    for pending in [false, true] {
        assert_eq!(index_failure(&status(true, pending)), None);
        // The caller still reads why the run before failed (#2092: a build script that
        // cannot start on the node fails every run the same way).
        let text = index_building(&status(true, pending)).unwrap();
        assert!(
            text.ends_with(&format!("; its last build failed: {error}")),
            "{text}"
        );
        let text = index_failure(&status(false, pending)).unwrap();
        assert_eq!(text, format!("the ridx index of w failed: {error}"));
    }
}
