/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Which roots of a `ridx/status` result have no build running and none queued.

use super::start::idle_unbuilt_roots;
use serde_json::json;

#[test]
fn only_an_unbuilt_root_without_a_build_or_an_error_is_idle() {
    let idle = json!({"roots": [
        {"root": "/a", "indexed": false, "building": false, "error": null},
        {"root": "/b", "indexed": false},
    ]});
    assert_eq!(idle_unbuilt_roots(&idle), vec!["/a", "/b"]);
}

#[test]
fn a_root_building_indexed_failed_or_with_changes_waiting_is_not_idle() {
    for root in [
        json!({"root": "/w", "indexed": false, "building": true}),
        json!({"root": "/w", "indexed": true, "building": false}),
        json!({"root": "/w", "indexed": true, "building": true}),
        json!({"root": "/w", "indexed": false, "building": false, "error": "no driver"}),
        json!({"root": "/w", "indexed": false, "building": false, "pendingChanges": true}),
    ] {
        assert!(
            idle_unbuilt_roots(&json!({"roots": [root.clone()]})).is_empty(),
            "{root}"
        );
    }
    assert!(idle_unbuilt_roots(&json!({"roots": []})).is_empty());
    assert!(idle_unbuilt_roots(&json!({})).is_empty());
}
