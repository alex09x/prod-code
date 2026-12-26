/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::*;
use serde_json::json;

fn root(files: Value, count: u64) -> Value {
    json!({ "root": "/w", "indexed": true, "building": true, "buildingForMs": 700,
        "outdatedFiles": [], "changedFiles": files, "changedFileCount": count })
}

fn names(roots: Value) -> Option<String> {
    let status = json!({ "roots": roots });
    lacking(&status).map(|lacks| lacks.files.join(" "))
}

#[test]
fn a_server_that_goes_by_the_text_of_changed_sources_can_answer_early() {
    let two = json!(["/w/src/a.rs", "/w/b.rs"]);
    assert_eq!(
        names(json!([root(two.clone(), 2)])).unwrap(),
        "src/a.rs b.rs"
    );
    assert_eq!(names(json!([root(json!([]), 0)])).unwrap(), "");
    // ridx names a hundred files at most.
    assert_eq!(names(json!([root(two, 101)])), None);
    for file in [
        "Cargo.toml",
        "a/build.rs",
        ".cargo/config.toml",
        "rust-toolchain",
    ] {
        let files = json!(["/w/src/a.rs", format!("/w/{file}")]);
        assert_eq!(names(json!([root(files, 2)])), None, "{file}");
    }
    for file in [
        "src/rebuild.rs",
        "src/words.json",
        "ci/cargo.toml",
        ".cargo.yml",
    ] {
        let files = json!([format!("/w/{file}")]);
        assert_eq!(names(json!([root(files, 1)])).unwrap(), file);
    }

    // Every root has to have an index, and to say which files changed.
    let one = root(json!(["/w/b.rs"]), 1);
    for (member, value) in [("indexed", json!(false)), ("changedFiles", json!(null))] {
        let mut other = root(json!([]), 0);
        assert_eq!(names(json!([one, other])).unwrap(), "b.rs");
        other[member] = value;
        assert_eq!(names(json!([one, other])), None, "{member}");
    }
    // Up to 0.5 ridx answers from the text that it has indexed, and does not have the member.
    let mut old = root(json!([]), 0);
    old.as_object_mut().unwrap().remove("outdatedFiles");
    assert_eq!(names(json!([one, old])), None);
    assert_eq!(lacking(&json!({})), None);
}

#[test]
fn a_run_that_failed_holds_no_question_up() {
    let mut failed = root(json!(["/w/Cargo.toml"]), 1);
    failed["pendingChanges"] = true.into();
    failed["error"] = "ridx index failed: no package `nope` (output in /w/target/log)".into();
    // The next run is going.
    assert_eq!(names(json!([failed])), None);
    failed["building"] = false.into();
    let status = json!({ "roots": [failed] });
    let lacks = lacking(&status).expect("nothing to wait for");
    assert_eq!(
        lacks.note().unwrap(),
        "the ridx index of w failed: no package `nope` (output in target/log). This answer comes \
         from the index of before that, so it can lack what changed since. The next change of a \
         file starts another build"
    );
}

/// A checkout whose manifest the node can never load collects changed files. With a hundred and one
/// of them references were refused until the manifest was mended.
#[test]
fn after_a_run_that_failed_a_cut_list_holds_no_question_up() {
    let mut failed = root(json!(["/w/a.rs"]), 101);
    assert_eq!(names(json!([failed])), None);
    failed["building"] = false.into();
    failed["pendingChanges"] = true.into();
    failed["error"] = "ridx index failed: no package `nope`".into();
    let status = json!({ "roots": [failed] });
    let note = lacking(&status).and_then(|lacks| lacks.note()).unwrap();
    assert!(note.contains("no package `nope`"), "{note}");
}

#[test]
fn a_server_that_has_just_started_says_that_it_compares() {
    let mut started = root(json!([]), 0);
    started["outdatedFiles"] = Value::Null;
    let status = json!({ "roots": [root(json!([]), 0), started] });
    let lacks = lacking(&status).unwrap();
    assert_eq!(lacks.comparing, Some(Duration::from_millis(700)));
    let note = lacks.note().unwrap();
    assert!(note.starts_with("the server has just started"), "{note}");
    // One change since then hid that everything else is still compared, and a type in the changed
    // file itself had no note at all.
    started["changedFiles"] = json!(["/w/a.rs"]);
    started["changedFileCount"] = 1.into();
    let status = json!({ "roots": [started] });
    let lacks = lacking(&status).unwrap();
    assert!(lacks.comparing.is_some());
    let note = lacks.note_on_types(Some("a.rs")).unwrap();
    assert!(
        note.contains("builds it anew. Since then a.rs changed. This answer goes"),
        "{note}"
    );
    assert_eq!(lacks.note(), Some(note));
    // Nothing is going, so the index is the one of now.
    started["changedFiles"] = json!([]);
    started["changedFileCount"] = 0.into();
    started["building"] = false.into();
    let status = json!({ "roots": [started] });
    assert_eq!(lacking(&status), Some(Lacking::default()));
    assert_eq!(Lacking::default().note(), None);
}

#[test]
fn a_note_names_the_files_and_what_their_text_does_not_tell() {
    let note = |files: &[&'static str]| {
        let lacks = Lacking {
            files: files.to_vec(),
            ..Lacking::default()
        };
        lacks.note().unwrap()
    };
    let one = "a.rs changed and is not in the index yet. This answer goes by the saved text of \
               Rust files. If that change gives something another type or generates code, ask \
               again in half a minute";
    assert_eq!(note(&["a.rs"]), one);
    let two = "a.rs and b.rs changed and are not in the index yet. This answer";
    assert!(note(&["a.rs", "b.rs"]).starts_with(two));
    let four = note(&["a.rs", "b.rs", "c.rs", "d.rs"]);
    assert!(four.starts_with("a.rs, b.rs and 2 more changed and are"));
    // A type in the file that is asked about comes from its text of now.
    let lacks = |files: &[&'static str]| Lacking {
        files: files.to_vec(),
        ..Lacking::default()
    };
    let asked = Some("src/a.rs");
    assert_eq!(lacks(&["src/a.rs"]).note_on_types(asked), None);
    let note = lacks(&["src/a.rs", "a.rs"]).note_on_types(asked).unwrap();
    assert!(
        note.starts_with("a.rs changed and is not in the index yet. A type"),
        "{note}"
    );
    let failed = Lacking {
        failure: Some("no package".to_string()),
        ..Lacking::default()
    };
    assert_eq!(failed.note_on_types(asked), failed.note());

    // The server names a hundred files of a list, and how many there are.
    assert_eq!(listed(&["a.rs"], 3), "a.rs and 2 more");
    assert_eq!(listed(&["a.rs", "b.rs"], 200), "a.rs, b.rs and 198 more");
}
