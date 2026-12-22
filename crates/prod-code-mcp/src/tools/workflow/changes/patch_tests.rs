/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::tests::{plan, refusal, run, text, tree};
use serde_json::json;

const PATCH: &str = r"From: someone
diff --git a/src/a.rs b/src/a.rs
index 111..222 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -1,3 +1,4 @@
 one
-two
+2
+2.5
 three
@@ -5,2 +6,1 @@ five
 five
-six
diff --git a/old.txt b/new/name.txt
similarity index 50%
rename from old.txt
rename to new/name.txt
--- a/old.txt
+++ b/new/name.txt
@@ -1 +1 @@
-old
+new
diff --git a/added.txt b/added.txt
new file mode 100644
--- /dev/null
+++ b/added.txt
@@ -0,0 +1 @@
+added
\ No newline at end of file
diff --git a/gone.txt b/gone.txt
deleted file mode 100644
--- a/gone.txt
+++ /dev/null
@@ -1 +0,0 @@
-gone
";

#[test]
fn a_patch_with_several_hunks_moves_creates_and_deletes() {
    let dir = tree(&[
        ("src/a.rs", "one\ntwo\nthree\nfour\nfive\nsix\n"),
        ("old.txt", "old\n"),
        ("gone.txt", "gone\n"),
    ]);
    let root = dir.path();
    let args = json!({"patch":PATCH,"edits":[{"path":"src/a.rs","old":"four","new":"4"}]});
    let preview = plan(root, args.clone()).unwrap();
    run(root, args).unwrap();
    assert_eq!(text(root, "src/a.rs"), "one\n2\n2.5\nthree\n4\nfive\n");
    assert_eq!(text(root, "new/name.txt"), "new\n");
    assert_eq!(text(root, "added.txt"), "added");
    assert!(!root.join("gone.txt").exists() && !root.join("old.txt").exists());

    // What a preview prints is a patch it accepts.
    let again = tree(&[
        ("src/a.rs", "one\ntwo\nthree\nfour\nfive\nsix\n"),
        ("old.txt", "old\n"),
        ("gone.txt", "gone\n"),
    ]);
    run(again.path(), json!({"patch":preview.diff})).unwrap();
    for path in ["src/a.rs", "new/name.txt", "added.txt"] {
        assert_eq!(text(again.path(), path), text(root, path), "{path}");
    }
}

#[test]
fn a_hunk_fits_at_its_line_or_at_one_other_place() {
    let dir = tree(&[("a", "x\nsame\ny\nsame\nz\nonly\n")]);
    let root = dir.path();
    let patch = |hunk: &str| json!({"patch":format!("--- a/a\n+++ b/a\n{hunk}")});
    let after = |hunk: &str| {
        let preview = plan(root, patch(hunk)).unwrap();
        preview.texts[0].1.clone()
    };
    // The line the hunk names decides between equal places.
    assert_eq!(
        after("@@ -4 +4 @@\n-same\n+4\n"),
        "x\nsame\ny\n4\nz\nonly\n"
    );
    // A file that moved on since the diff was made still has one place for it.
    assert_eq!(
        after("@@ -1 +1 @@\n-only\n+6\n"),
        "x\nsame\ny\nsame\nz\n6\n"
    );
    let message = refusal(root, patch("@@ -1 +1 @@\n-same\n+4\n"));
    assert!(message.contains("lines 2, 4"), "{message}");
    for (hunk, reason) in [
        ("@@ -1 +1 @@\n-absent\n+4\n", "not in the file"),
        ("@@ -1 +1,2 @@\n-x\n-same\n", "do not fit"),
        ("@@ -1,2 +1 @@\n-x\n", "cut short"),
        ("@@ -9,0 +10 @@\n+4\n", "after line 9"),
        ("old mode 100644\n", "unexpected line"),
    ] {
        let message = refusal(root, patch(hunk));
        assert!(message.contains(reason), "{reason}: {message}");
    }
    for (patch, reason) in [
        (
            "diff --git a/a b/a\nold mode 100644\nnew mode 100755\n",
            "unsupported line",
        ),
        (
            "diff --git a/a b/b\ncopy from a\ncopy to b\n",
            "unsupported line",
        ),
        ("diff --git a/n b/n\nnew file mode 120000\n", "120000"),
        (
            "--- a/a\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n",
            "whole current text",
        ),
        ("no patch at all\n", "names no file"),
    ] {
        let message = refusal(root, json!({"patch":patch}));
        assert!(message.contains(reason), "{reason}: {message}");
    }
}

#[test]
fn a_patch_keeps_crlf_and_a_missing_final_newline() {
    let dir = tree(&[("a", "one\r\ntwo\r\nthree"), ("b", "one\ntwo")]);
    let root = dir.path();
    let patch = "--- a/a\n+++ b/a\n@@ -1,3 +1,4 @@\n one\n-two\n+2\n+2.5\n three\n\
                 --- a/b\n+++ b/b\n@@ -1,2 +1,3 @@\n one\n two\n+three\n";
    run(root, json!({"patch":patch})).unwrap();
    assert_eq!(text(root, "a"), "one\r\n2\r\n2.5\r\nthree");
    assert_eq!(text(root, "b"), "one\ntwo\nthree");
    let marked = "--- a/b\n+++ b/b\n@@ -3 +3 @@\n-three\n\\ No newline at end of file\n+3\n";
    run(root, json!({"patch":marked})).unwrap();
    assert_eq!(text(root, "b"), "one\ntwo\n3\n");
}
