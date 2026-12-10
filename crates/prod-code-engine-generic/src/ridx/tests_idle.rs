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

fn text_of(root: serde_json::Value, started: &[&str]) -> String {
    let started: Vec<String> = started.iter().map(|s| s.to_string()).collect();
    super::status::index_behind(&json!({"roots": [root]}), &started).unwrap()
}

#[test]
fn the_three_unbuilt_states_read_differently() {
    let building = text_of(
        json!({"root": "/w", "indexed": false, "building": true, "buildingForMs": 42_000}),
        &[],
    );
    assert!(
        building.contains("being built for the first time"),
        "{building}"
    );
    assert!(building.contains("running for 42s"), "{building}");
    assert!(building.contains("a minute or two"), "{building}");

    let idle = text_of(
        json!({"root": "/w", "indexed": false, "building": false}),
        &[],
    );
    assert!(idle.contains("no build is running"), "{idle}");
    assert!(
        idle.contains("retry once, then restart or reload the workspace"),
        "{idle}"
    );
    assert!(!idle.contains("a minute or two"), "{idle}");

    let started = text_of(
        json!({"root": "/w", "indexed": false, "building": false}),
        &["/w"],
    );
    assert!(started.contains("was just started"), "{started}");
    assert!(started.contains("a minute or two"), "{started}");

    let failed = json!({"roots": [{"root": "/w", "indexed": false, "error": "no driver"}]});
    let failure = super::status::index_failure(&failed).unwrap();
    assert_eq!(failure, "the ridx index of w failed: no driver");

    assert_ne!(building, idle);
    assert_ne!(building, started);
    assert_ne!(idle, started);
    assert!(!failure.contains("no build is running") && !failure.contains("a minute or two"));
}

#[test]
fn changes_waiting_without_a_build_is_not_a_running_build() {
    let queued = text_of(
        json!({"root": "/w", "indexed": false, "building": false, "pendingChanges": true}),
        &[],
    );
    assert!(queued.contains("not running yet"), "{queued}");
    assert!(!queued.contains("being built"), "{queued}");
    assert!(!queued.contains("a minute or two"), "{queued}");
}

#[test]
fn only_the_root_that_was_started_reads_as_just_started() {
    let status = json!({"roots": [
        {"root": "/other", "indexed": false, "building": false},
        {"root": "/w", "indexed": false, "building": false},
    ]});
    let started = vec!["/w".to_string()];
    let text = super::status::index_behind(&status, &started).unwrap();
    assert!(
        text.contains("of other ") && text.contains("no build is running"),
        "{text}"
    );
    assert!(!text.contains("a minute or two"), "{text}");
    let other = vec!["/other".to_string()];
    let text = super::status::index_behind(&status, &other).unwrap();
    assert!(
        text.contains("of other ") && text.contains("just started"),
        "{text}"
    );
}

#[test]
fn a_message_names_the_root_without_its_directory() {
    let root = "/Users/someone/work/project";
    let status = json!({"roots": [{"root": root, "indexed": false, "building": false}]});
    let text = super::status::index_behind(&status, &[]).unwrap();
    assert!(text.contains("of project "), "{text}");
    assert!(
        !text.contains("someone") && !text.contains("/Users"),
        "{text}"
    );
    let failed = json!({"roots": [{"root": root, "error": "no driver"}]});
    let text = super::status::index_failure(&failed).unwrap();
    assert!(!text.contains("someone"), "{text}");
}

#[test]
fn a_started_root_is_forgotten_once_it_is_building_indexed_or_failed() {
    let started = vec!["/w".to_string(), "/x".to_string()];
    let status = json!({"roots": [
        {"root": "/w", "indexed": false, "building": true},
        {"root": "/x", "indexed": false, "building": false},
    ]});
    assert_eq!(
        super::start::still_idle(&started, &status),
        vec!["/x".to_string()]
    );
    let done = json!({"roots": [{"root": "/x", "indexed": true}]});
    assert!(super::start::still_idle(&started, &done).is_empty());
}
