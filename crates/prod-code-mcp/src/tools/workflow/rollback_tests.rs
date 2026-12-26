/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Handles, checkpoints and rollback through the steps of a workflow, without a language server.

use super::*;
use crate::cluster::PlacementStore;
use std::fs;

struct Checkout {
    dir: tempfile::TempDir,
    state: tempfile::TempDir,
}

impl Checkout {
    fn new(files: &[(&str, &str)]) -> Self {
        let checkout = Self {
            dir: tempfile::tempdir().unwrap(),
            state: tempfile::tempdir().unwrap(),
        };
        for (path, text) in files {
            checkout.write(path, text);
        }
        checkout
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn text(&self, path: &str) -> String {
        fs::read_to_string(self.root().join(path)).unwrap()
    }

    fn has(&self, path: &str) -> bool {
        self.root().join(path).exists()
    }

    async fn step(&self, tool: &str, args: Value) -> Result<Value> {
        let store = PlacementStore::at(self.state.path().join("placement.json"));
        let remote = "127.0.0.1:1".parse().unwrap();
        let value = invoke_with(&store, remote, self.root(), tool, args).await;
        crate::sync::clear_sync_cache(&self.root().canonicalize().unwrap());
        value
    }

    /// Previews and applies `edits`; the checkpoint of the change set.
    async fn apply(&self, edits: Value) -> String {
        let preview = self.step("preview", json!({"edits":edits})).await.unwrap();
        let applied = self.step("apply", json!({"files":preview["files"]})).await;
        let checkpoint = &applied.unwrap()["checkpoint"];
        checkpoint.as_str().unwrap().to_string()
    }

    async fn rollback(&self, checkpoint: &str, files: &[&str]) -> Result<Value> {
        let args = json!({"checkpoint":checkpoint,"files":files});
        self.step("rollback", args).await
    }

    async fn read(&self, args: Value) -> Value {
        self.step("read", args).await.unwrap()
    }

    async fn refusal(&self, tool: &str, args: Value) -> String {
        format!("{:#}", self.step(tool, args).await.unwrap_err())
    }
}

fn effects(error: &anyhow::Error) -> &Value {
    let failure = error.downcast_ref::<operation_failure::OperationFailure>();
    &failure.unwrap().effects
}

const LINES: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n";

#[tokio::test]
async fn every_effect_of_a_change_set_is_taken_back() {
    let checkout = Checkout::new(&[
        ("a.txt", "one\n"),
        ("b.txt", "b\n"),
        ("c.txt", "c\r\nlast"),
        ("kept.txt", "kept\n"),
    ]);
    let checkpoint = checkout
        .apply(json!([
            {"path":"a.txt","old":"one","new":"two"},
            {"op":"move_file","path":"b.txt","to":"dir/b.txt"},
            {"path":"b.txt","old":"b","new":"B"},
            {"op":"delete_file","path":"c.txt"},
            {"op":"create_file","path":"d.txt","text":"d\n"},
        ]))
        .await;
    checkout.write("kept.txt", "edited since\n");

    let undone = checkout.rollback(&checkpoint, &[]).await.unwrap();
    assert_eq!(undone["effects"]["status"], "applied", "{undone}");
    let states = undone["files"].as_array().unwrap();
    assert!(states.iter().all(|file| file["state"] == "restored"));
    assert_eq!(checkout.text("a.txt"), "one\n");
    assert_eq!(checkout.text("b.txt"), "b\n");
    assert_eq!(checkout.text("c.txt"), "c\r\nlast");
    assert!(!checkout.has("d.txt") && !checkout.has("dir/b.txt"));
    assert_eq!(checkout.text("kept.txt"), "edited since\n");

    // A second time there is nothing to do, and the rollback can itself be taken back.
    let again = checkout.rollback(&checkpoint, &[]).await.unwrap();
    assert_eq!(again["effects"]["status"], "nothing_to_do", "{again}");
    let redo = undone["checkpoint"].as_str().unwrap();
    checkout.rollback(redo, &[]).await.unwrap();
    assert_eq!(checkout.text("a.txt"), "two\n");
    assert_eq!(checkout.text("dir/b.txt"), "B\n");
    assert!(checkout.has("d.txt") && !checkout.has("c.txt"));
}

#[tokio::test]
async fn later_edits_elsewhere_in_the_file_survive_a_rollback() {
    let checkout = Checkout::new(&[("a.txt", LINES), ("b.txt", LINES)]);
    let checkpoint = checkout
        .apply(json!([
            {"path":"a.txt","old":"2\n3\n","new":"two\n"},
            {"path":"b.txt","old":"2\n3\n","new":"two\n"},
            {"op":"move_file","path":"b.txt","to":"moved.txt"},
        ]))
        .await;
    for path in ["a.txt", "moved.txt"] {
        checkout.write(path, &checkout.text(path).replace("11\n", "11\nmine\n"));
    }
    let undone = checkout.rollback(&checkpoint, &[]).await.unwrap();
    assert_eq!(undone["files"][0]["state"], "merged", "{undone}");
    for path in ["a.txt", "b.txt"] {
        assert_eq!(checkout.text(path), LINES.replace("11\n", "11\nmine\n"));
    }
}

#[tokio::test]
async fn a_conflict_stops_the_whole_rollback_until_the_file_is_left_out() {
    let checkout = Checkout::new(&[("a.txt", "one\n"), ("b.txt", "one\n"), ("c.txt", "c\n")]);
    let checkpoint = checkout
        .apply(json!([
            {"path":"a.txt","old":"one","new":"two"},
            {"path":"b.txt","old":"one","new":"two"},
            {"op":"delete_file","path":"c.txt"},
            {"op":"create_file","path":"d.txt","text":"d\n"},
        ]))
        .await;
    checkout.write("b.txt", "mine\n");
    checkout.write("c.txt", "mine\n");
    checkout.write("d.txt", "mine\n");

    let error = checkout.rollback(&checkpoint, &[]).await.unwrap_err();
    let report = effects(&error);
    assert_eq!(report["status"], "refused", "{report}");
    assert_eq!(report["writes"], 0);
    let states: Vec<_> = report["files"].as_array().unwrap().iter().collect();
    let conflicts: Vec<_> = states
        .iter()
        .filter(|file| file["state"] == "conflict" && file["reason"].is_string())
        .map(|file| file["path"].as_str().unwrap())
        .collect();
    assert_eq!(conflicts, ["b.txt", "c.txt", "d.txt"], "{report}");
    assert_eq!(checkout.text("a.txt"), "two\n");

    checkout.rollback(&checkpoint, &["a.txt"]).await.unwrap();
    assert_eq!(checkout.text("a.txt"), "one\n");
    for path in ["b.txt", "c.txt", "d.txt"] {
        assert_eq!(checkout.text(path), "mine\n", "{path}");
    }
    let unknown = checkout.rollback(&checkpoint, &["z.txt"]).await;
    assert!(unknown.unwrap_err().to_string().contains("does not hold"));
}

/// A write cut short leaves some files as planned and the others as they were.
#[tokio::test]
async fn an_interrupted_write_is_taken_back_as_far_as_it_came() {
    let checkout = Checkout::new(&[("a.txt", "one\n"), ("b.txt", "one\n"), ("c.txt", "c\n")]);
    let checkpoint = checkout
        .apply(json!([
            {"path":"a.txt","old":"one","new":"two"},
            {"path":"b.txt","old":"one","new":"two"},
            {"op":"move_file","path":"c.txt","to":"moved.txt"},
            {"op":"create_file","path":"d.txt","text":"d\n"},
        ]))
        .await;
    checkout.write("b.txt", "one\n");
    fs::rename(
        checkout.root().join("moved.txt"),
        checkout.root().join("c.txt"),
    )
    .unwrap();
    fs::remove_file(checkout.root().join("d.txt")).unwrap();

    let undone = checkout.rollback(&checkpoint, &[]).await.unwrap();
    let states: Vec<_> = undone["files"].as_array().unwrap().iter().collect();
    let states: Vec<_> = states.iter().map(|file| &file["state"]).collect();
    assert_eq!(states, ["restored", "already", "already", "already"]);
    assert_eq!(checkout.text("a.txt"), "one\n");
}

/// Checkpoints are of one checkout, private to the user, listed newest first and never needed by
/// a write that did not happen.
#[tokio::test]
async fn checkpoints_are_kept_per_checkout() {
    let checkout = Checkout::new(&[("a.txt", "one\n")]);
    let first = checkout
        .apply(json!([{"path":"a.txt","old":"one","new":"two"}]))
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    let second = checkout
        .apply(json!([{"path":"a.txt","old":"two","new":"three"}]))
        .await;
    let list = checkout.step("checkpoints", json!({})).await.unwrap();
    assert_eq!(list["items"][0]["checkpoint"], *second, "{list}");
    assert_eq!(list["items"][1]["checkpoint"], *first, "{list}");
    assert_eq!(list["items"][0]["files"][0]["path"], "a.txt");

    let other = Checkout {
        dir: tempfile::tempdir().unwrap(),
        state: checkout.state,
    };
    let foreign = other.rollback(&first, &[]).await.unwrap_err();
    assert!(foreign.to_string().contains("no checkpoint"), "{foreign}");
    let traversal = other.rollback("../placement", &[]).await.unwrap_err();
    assert!(traversal.to_string().contains("not a checkpoint id"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let dir = fs::read_dir(other.state.path().join("checkpoints"))
            .unwrap()
            .next();
        let dir = dir.unwrap().unwrap().path();
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join(format!("{first}.json"))), 0o600);
        // With this file the client can tell when the checkout is gone.
        let of = fs::read(dir.join(crate::gone_checkouts::CHECKPOINTS_OF)).unwrap();
        let of: std::path::PathBuf = serde_json::from_slice(&of).unwrap();
        assert_eq!(of, checkout.dir.path().canonicalize().unwrap());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_deleted_script_comes_back_executable() {
    use std::os::unix::fs::PermissionsExt as _;
    let checkout = Checkout::new(&[("run.sh", "#!/bin/sh\n")]);
    let path = checkout.root().join("run.sh");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    let checkpoint = checkout
        .apply(json!([{"op":"delete_file","path":"run.sh"}]))
        .await;
    assert!(!path.exists());
    checkout.rollback(&checkpoint, &[]).await.unwrap();
    let mode = fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
}

/// A check that fails says so and leaves the applied files alone.
#[tokio::test]
async fn a_failed_check_takes_nothing_back() {
    let checkout = Checkout::new(&[("p/a.go", "package one\n"), ("go.mod", "module a\n")]);
    let store = PlacementStore::at(checkout.state.path().join("placement.json"));
    let plan = json!({"apply":true,"timeout_ms":5000,"steps":[
        {"id":"p","tool":"preview","args":{"edits":[{"path":"p/a.go","old":"one","new":"two"}]}},
        {"id":"w","tool":"apply","args":{"files":{"$ref":"p#/files"}}},
        {"id":"v","tool":"verify","args":{"path":"p/a.go","kind":"check"}}
    ]});
    let remote = "127.0.0.1:1".parse().unwrap();
    let result = execute_with(&store, remote, checkout.root(), plan)
        .await
        .unwrap();
    crate::sync::clear_sync_cache(&checkout.root().canonicalize().unwrap());
    let report = test_support::report(&result);
    assert_eq!(report["steps"][1]["effects"]["status"], "applied");
    assert_eq!(report["steps"][2]["status"], "error", "{report}");
    assert_eq!(checkout.text("p/a.go"), "package two\n");
}

#[tokio::test]
async fn a_handle_names_what_was_read_until_the_file_changes() {
    let checkout = Checkout::new(&[("a.txt", LINES), ("b.txt", "b\n")]);
    let range = json!({"start_line":2,"end_line":3});
    let read = checkout.read(json!({"path":"a.txt","range":range})).await;
    assert_eq!(read["text"], "2\n3\n");
    assert_eq!(read["total_lines"], 12);
    let handle = read["handle"].clone();
    let columns = json!({"start_line":10,"start_character":2,"end_line":10,"end_character":3});
    let part = checkout.read(json!({"path":"a.txt","range":columns})).await;
    assert_eq!(part["text"], "0");

    // Both name the text that was read, though the first edit changes the lines below it.
    let checkpoint = checkout
        .apply(json!([
            {"op":"replace","handle":handle,"text":"two\nand\nthree\n"},
            {"op":"insert_after","handle":part["handle"],"text":"!"},
        ]))
        .await;
    let expected = LINES.replace("2\n3\n4", "two\nand\nthree\n4");
    assert_eq!(checkout.text("a.txt"), expected.replace("10", "10!"));

    let edit = json!({"edits":[{"op":"delete","handle":handle}]});
    let stale = checkout.refusal("preview", edit.clone()).await;
    assert!(stale.contains("stale"), "{stale}");
    checkout.rollback(&checkpoint, &[]).await.unwrap();
    let preview = checkout.step("preview", edit).await.unwrap();
    assert!(preview["diff"].as_str().unwrap().contains("-2\n-3\n"));

    let other = Checkout::new(&[("a.txt", LINES)]);
    let foreign = json!({"edits":[{"op":"delete","handle":handle}]});
    let foreign = other.refusal("preview", foreign).await;
    assert!(foreign.contains("another checkout"), "{foreign}");
}

#[tokio::test]
async fn reading_stays_inside_the_checkout_and_its_limits() {
    let checkout = Checkout::new(&[("big.txt", &"x\n".repeat(40_000)), ("empty.txt", "")]);
    for (args, reason) in [
        (json!({"path":"big.txt"}), "at most"),
        (json!({"path":"empty.txt"}), "is empty"),
        (json!({}), "needs a path or a symbol"),
        (json!({"path":"missing.txt"}), "missing.txt"),
        (json!({"path":"../outside.txt"}), "outside"),
    ] {
        let message = checkout.refusal("read", args).await;
        assert!(message.contains(reason), "{message}");
    }
    for handle in [
        "",
        "a#1",
        "a.txt#1-2@zz.yy",
        "a.txt#1:2-3@0123456789ab.01234567",
    ] {
        let edit = json!({"edits":[{"op":"delete","handle":handle}]});
        let message = checkout.refusal("preview", edit).await;
        assert!(message.contains("not a handle"), "{message}");
    }
}
