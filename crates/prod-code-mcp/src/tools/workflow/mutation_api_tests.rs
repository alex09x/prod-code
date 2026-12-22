/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::*;

#[tokio::test]
async fn preview_apply_preview_runs_through_public_dispatch_and_keeps_effects() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::write(root.join("sample.rs"), "pub fn answer() -> u32 { 1 }\n").unwrap();
    let store = crate::cluster::PlacementStore::default();
    let result = super::super::execute_tool_with(store, "127.0.0.1:1".parse().unwrap(), root, "code_workflow", json!({
        "apply":true,"timeout_ms":2000,"steps":[
            {"id":"proposal","tool":"preview","args":{"edits":[{"path":"sample.rs","old":"{ 1 }","new":"{ 2 }"}]}},
            {"id":"write","tool":"apply","args":{"files":{"$ref":"proposal#/files"}}},
            {"id":"after","tool":"preview","args":{"edits":[{"path":"sample.rs","old":"{ 2 }","new":"{ 3 }"}]}}
        ]
    })).await.unwrap();
    let report = super::test_support::report(&result);
    assert_eq!(report["status"], "complete", "{report}");
    assert!(report["steps"][1].get("value").is_none());
    assert_eq!(report["steps"][1]["effects"]["status"], "applied");
    assert_eq!(
        std::fs::read_to_string(root.join("sample.rs")).unwrap(),
        "pub fn answer() -> u32 { 2 }\n"
    );
}

#[tokio::test]
async fn stale_preview_is_a_structured_zero_write_refusal() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::write(root.join("sample.rs"), "old\n").unwrap();
    let remote = "127.0.0.1:1".parse().unwrap();
    let placement = crate::cluster::PlacementStore::default();
    let preview = mutations::invoke(
        &placement,
        remote,
        root,
        "preview",
        json!({"edits":[{"path":"sample.rs","old":"old","new":"proposed"}]}),
    )
    .await
    .unwrap();
    std::fs::write(root.join("sample.rs"), "old\n// external change\n").unwrap();
    let error = mutations::invoke(
        &placement,
        remote,
        root,
        "apply",
        json!({"files":preview["files"]}),
    )
    .await
    .unwrap_err();
    let failure = error
        .downcast_ref::<operation_failure::OperationFailure>()
        .unwrap();
    assert_eq!(failure.effects["status"], "refused");
    assert_eq!(failure.effects["writes"], 0);
    assert_eq!(
        std::fs::read_to_string(root.join("sample.rs")).unwrap(),
        "old\n// external change\n"
    );
}

#[tokio::test]
async fn cancelled_lock_wait_does_not_leave_a_pending_write() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::write(root.join("sample.rs"), "old\n").unwrap();
    let remote = "127.0.0.1:1".parse().unwrap();
    let preview = mutations::invoke(
        &crate::cluster::PlacementStore::default(),
        remote,
        root,
        "preview",
        json!({"edits":[{"path":"sample.rs","old":"old","new":"new"}]}),
    )
    .await
    .unwrap();
    let guard = super::super::workspace_writer::workspace_writer_gate(root)
        .lock_owned()
        .await;
    let result = execute(
        remote,
        root,
        json!({"apply":true,"timeout_ms":20,"steps":[{
            "id":"write","tool":"apply","args":{"files":preview["files"]}
        }]}),
    )
    .await
    .unwrap();
    drop(guard);
    let report = super::test_support::report(&result);
    assert_eq!(report["steps"][0]["effects"]["status"], "not_confirmed");
    assert_eq!(
        std::fs::read_to_string(root.join("sample.rs")).unwrap(),
        "old\n"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn replacement_preserves_existing_executable_permission_bits() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("script.py");
    std::fs::write(&path, "#!/usr/bin/env python3\nprint(1)\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let remote = "127.0.0.1:1".parse().unwrap();
    let placement = crate::cluster::PlacementStore::default();
    let preview = mutations::invoke(
        &placement,
        remote,
        temp.path(),
        "preview",
        json!({"edits":[{"path":"script.py","old":"print(1)","new":"print(2)"}]}),
    )
    .await
    .unwrap();
    mutations::invoke(
        &placement,
        remote,
        temp.path(),
        "apply",
        json!({"files":preview["files"]}),
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o755
    );
}

#[tokio::test]
async fn an_applied_change_set_reports_the_effect_on_every_file() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for (path, text) in [("a.txt", "one\ntwo\n"), ("b.txt", "b\n"), ("c.txt", "c\n")] {
        std::fs::write(root.join(path), text).unwrap();
    }
    let result = execute(
        "127.0.0.1:1".parse().unwrap(),
        root,
        json!({"apply":true,"timeout_ms":5000,"steps":[
            {"id":"proposal","tool":"preview","args":{
                "edits":[
                    {"path":"a.txt","old":"one","new":"1"},
                    {"op":"append","path":"a.txt","text":"three\n"},
                    {"op":"move_file","path":"b.txt","to":"sub/b.txt"},
                    {"op":"create_file","path":"d.txt","text":"d\n"},
                ],
                "patch":"--- a/c.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-c\n"
            }},
            {"id":"write","tool":"apply","args":{"files":{"$ref":"proposal#/files"}}}
        ]}),
    )
    .await
    .unwrap();
    crate::sync::clear_sync_cache(&root.canonicalize().unwrap());
    let report = super::test_support::report(&result);
    let write = &report["steps"][1];
    assert_eq!(write["effects"]["status"], "applied", "{report}");
    assert_eq!(
        write["effects"]["files"],
        json!([
            {"path":"a.txt","effect":"modify","added":2,"removed":1},
            {"path":"b.txt","effect":"move","to":"sub/b.txt","added":0,"removed":0},
            {"path":"d.txt","effect":"create","added":1,"removed":0},
            {"path":"c.txt","effect":"delete","added":0,"removed":1},
        ])
    );
    assert_eq!(
        write["value"]["touched"],
        json!(["a.txt", "b.txt", "sub/b.txt", "d.txt", "c.txt"])
    );
}

#[tokio::test]
async fn a_validated_deletion_says_what_the_analyzers_cannot_see() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("a.txt"), "a\n").unwrap();
    let preview = mutations::invoke(
        &crate::cluster::PlacementStore::default(),
        "127.0.0.1:1".parse().unwrap(),
        temp.path(),
        "preview",
        json!({"edits":[{"op":"delete_file","path":"a.txt"}],"validate":true}),
    )
    .await
    .unwrap();
    assert_eq!(preview["validation"]["accepted"], Value::Null);
    assert_eq!(preview["validation"]["still_visible"], json!(["a.txt"]));
}

/// Analyzers that do not answer cost the preview its validation, not its diff.
#[tokio::test]
async fn a_preview_the_analyzers_cannot_check_is_still_returned() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("Cargo.toml"), "[package]\nname=\"x\"\n").unwrap();
    std::fs::write(temp.path().join("a.rs"), "fn a() {}\n").unwrap();
    // It accepts connections and never says a word.
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let result = execute(
        silent.local_addr().unwrap(),
        temp.path(),
        json!({"timeout_ms":2000,"steps":[{"id":"p","tool":"preview","args":{
            "edits":[{"path":"a.rs","old":"fn a","new":"fn b"}],"validate":true
        }}]}),
    )
    .await
    .unwrap();
    let report = super::test_support::report(&result);
    let value = &report["steps"][0]["value"];
    assert!(
        value["diff"].as_str().unwrap().contains("+fn b() {}"),
        "{report}"
    );
    assert_eq!(value["validation"]["accepted"], Value::Null, "{report}");
    assert!(value["validation"]["error"].is_string(), "{report}");
}

/// A change set of a linked worktree leaves the checkout it belongs to alone: its files, its
/// index and its uncommitted edits.
#[tokio::test]
async fn a_linked_worktree_is_edited_without_touching_the_original_checkout() {
    let temp = tempfile::tempdir().unwrap();
    let (main, linked) = (temp.path().join("main"), temp.path().join("linked"));
    std::fs::create_dir(&main).unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(&main)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    git(&["init", "-q"]);
    for path in ["a.txt", "b.txt", "staged.txt"] {
        std::fs::write(main.join(path), "one\n").unwrap();
    }
    git(&["add", "."]);
    git(&["commit", "-qm", "base"]);
    git(&["worktree", "add", "-q", linked.to_str().unwrap()]);
    std::fs::write(main.join("a.txt"), "uncommitted\n").unwrap();
    std::fs::write(main.join("staged.txt"), "staged\n").unwrap();
    git(&["add", "staged.txt"]);
    let state = || {
        (
            git(&["status", "--porcelain"]),
            git(&["ls-files", "--stage"]),
        )
    };
    let before = state();

    let result = execute(
        "127.0.0.1:1".parse().unwrap(),
        &main,
        json!({"workspace":linked,"apply":true,"timeout_ms":10000,"steps":[
            {"id":"proposal","tool":"preview","args":{"edits":[
                {"path":"a.txt","old":"one","new":"two"},
                {"op":"move_file","path":"b.txt","to":"dir/b.txt"},
            ]}},
            {"id":"write","tool":"apply","args":{"files":{"$ref":"proposal#/files"}}}
        ]}),
    )
    .await
    .unwrap();
    crate::sync::clear_sync_cache(&linked.canonicalize().unwrap());
    let report = super::test_support::report(&result);
    assert_eq!(report["status"], "complete", "{report}");
    assert_eq!(
        std::fs::read_to_string(linked.join("a.txt")).unwrap(),
        "two\n"
    );
    assert!(linked.join("dir/b.txt").exists() && !linked.join("b.txt").exists());
    assert_eq!(state(), before);
    assert_eq!(
        std::fs::read_to_string(main.join("a.txt")).unwrap(),
        "uncommitted\n"
    );
    assert!(main.join("b.txt").exists());
}
