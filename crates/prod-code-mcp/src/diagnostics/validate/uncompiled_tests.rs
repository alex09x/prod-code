/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::super::batch::{validate_moved_texts, validate_texts};
use super::*;
use crate::session::take_indexing_notes;
use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;

/// Rust Intelligence with a crate of `lib.rs` and the files that its text names with `mod`. What is
/// in no crate gets the hint as saved, and an error once it is edited.
async fn gateway(ws: &Workspace) -> ScriptedGateway {
    let root = ws.root();
    let open: Mutex<HashMap<String, String>> = Mutex::default();
    ScriptedGateway::start(move |method, params| {
        let document = &params["textDocument"];
        let uri = document["uri"].as_str().unwrap_or_default().to_string();
        let mut open = open.lock().unwrap();
        if method == "textDocument/didClose" {
            open.remove(&uri);
            return Value::Null;
        }
        if method == "textDocument/didOpen" {
            let text = document["text"].as_str().unwrap().to_string();
            open.insert(uri, text);
            return Value::Null;
        }
        if method != "textDocument/diagnostic" {
            return json!([]);
        }
        let name = uri.rsplit('/').next().unwrap();
        let library = open.iter().find(|(uri, _)| uri.ends_with("/lib.rs"));
        let library = library.map_or_else(|| ws_text(&root, "lib.rs"), |(_, text)| text.clone());
        if name == "lib.rs" || library.contains(&format!("mod {}", name.trim_end_matches(".rs"))) {
            let is_broken = open[&uri].contains("broken");
            return match is_broken {
                true => answers::error_at(1, 1, "E0425", "cannot find value `broken`"),
                false => answers::no_diagnostics(),
            };
        }
        if open[&uri] != ws_text(&root, name) {
            let data = r#"{"detail":"notInAnyCrate","reason":"diagnosticsUnavailable"}"#;
            return answers::failure(&format!("ridx has no diagnostics for version 2: {data}"));
        }
        json!({ "kind": "full", "items": [{ "code": "unlinked-file", "severity": 4,
            "message": "This file is not included in any crates",
            "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 0 } } }] })
    })
    .await
}

fn ws_text(root: &Path, name: &str) -> String {
    std::fs::read_to_string(root.join("src").join(name)).unwrap_or_default()
}

fn workspace() -> Workspace {
    Workspace::new(&[
        ("src/lib.rs", "mod used;\nfn old() {}\n"),
        ("src/used.rs", "crate::old();\n"),
        ("src/windows.rs", "crate::old();\n"),
        ("src/part.inc", "crate::old();\n"),
    ])
}

fn edit(file: &str, text: &str) -> (PathBuf, String) {
    (file.into(), text.to_string())
}

fn library() -> (PathBuf, String) {
    edit("src/lib.rs", "mod used;\nfn new() {}\n")
}

/// The files that are reported as not checked, and the note about them.
fn unchecked_in(reports: &[DiagnosticsReport], root: &Path) -> (Vec<String>, String) {
    let excluded = reports
        .iter()
        .filter(|r| r.is_platform_excluded().is_some());
    let files = excluded.map(|report| report.file.clone()).collect();
    let notes = take_indexing_notes(root).into_iter().map(|note| note.text);
    (files, notes.collect::<Vec<_>>().join("|"))
}

#[tokio::test]
async fn a_change_passes_with_code_that_is_not_compiled_here() {
    let ws = workspace();
    let gateway = gateway(&ws).await;
    let edits = [
        edit("src/part.inc", "crate::new();\n"),
        library(),
        edit("src/windows.rs", "crate::new();\n"),
        edit("src/used.rs", "crate::new();\n"),
    ];
    let reports = validate_texts(gateway.addr(), &ws.root(), &edits, &[]).await;
    let reports = reports.expect("the files that are compiled vouch for the others");
    // The callers go by the place of a file in the list.
    let files: Vec<&str> = reports.iter().map(|r| r.file.as_str()).collect();
    assert_eq!(
        files,
        [
            "src/part.inc",
            "src/lib.rs",
            "src/windows.rs",
            "src/used.rs"
        ]
    );
    assert!(reports.iter().all(DiagnosticsReport::ok), "{reports:?}");
    let (unchecked, note) = unchecked_in(&reports, &ws.root());
    assert_eq!(unchecked, ["src/part.inc", "src/windows.rs"]);
    // A piece can be compiled where another file includes it.
    assert!(
        note.contains("Not checked: src/part.inc. The analyzer takes only"),
        "{note}"
    );
    assert!(
        note.contains("Not checked: src/windows.rs. Nothing that is compiled"),
        "{note}"
    );

    // An error in what is compiled counts as before.
    let edits = [
        edit("src/lib.rs", "mod used;\nfn new() { broken }\n"),
        edit("src/windows.rs", "crate::new();\n"),
    ];
    let reports = validate_texts(gateway.addr(), &ws.root(), &edits, &[]).await;
    assert_eq!(reports.unwrap()[0].errors, 1);

    // So does a file that a refactoring only looks at.
    let also = [PathBuf::from("src/windows.rs")];
    let reports = validate_texts(gateway.addr(), &ws.root(), &[library()], &also).await;
    let (unchecked, _) = unchecked_in(&reports.unwrap(), &ws.root());
    assert_eq!(unchecked, ["src/windows.rs"]);

    // One of no language ended the whole call, forced or not.
    let also = ["src/part.inc", "src/used.rs"].map(PathBuf::from);
    let reports = validate_texts(gateway.addr(), &ws.root(), &[library()], &also).await;
    let reports = reports.expect("the others are checked");
    let files: Vec<&str> = reports.iter().map(|r| r.file.as_str()).collect();
    assert_eq!(files, ["src/lib.rs", "src/part.inc", "src/used.rs"]);
}

#[tokio::test]
async fn a_file_that_the_change_cuts_off_is_no_such_code() {
    let ws = workspace();
    let gateway = gateway(&ws).await;
    let refused = async |edits: &[(PathBuf, String)]| {
        let reports = validate_texts(gateway.addr(), &ws.root(), edits, &[]).await;
        let (_, note) = unchecked_in(&[], &ws.root());
        assert_eq!(note, "");
        format!("{:#}", reports.expect_err("not checked"))
    };
    // It was compiled before.
    let cut = edit("src/lib.rs", "fn new() {}\n");
    let why = refused(&[cut, edit("src/used.rs", "crate::new();\n")]).await;
    assert!(why.starts_with("src/used.rs was not validated"), "{why}");
    // One that nothing declares is new.
    let why = refused(&[library(), edit("src/extra.rs", "fn extra() {}\n")]).await;
    assert!(why.starts_with("src/extra.rs was not validated"), "{why}");
    // Nothing of the change was checked.
    let why = refused(&[edit("src/windows.rs", "crate::new();\n")]).await;
    assert!(why.starts_with("src/windows.rs was not validated"), "{why}");
}

/// The folder of a renamed module has its code for other platforms too.
#[tokio::test]
async fn code_that_is_not_compiled_can_move() {
    let ws = workspace();
    let gateway = gateway(&ws).await;
    let edits = [library(), edit("src/win.rs", "crate::old();\n")];
    let from = |from: &str| [(PathBuf::from("src/win.rs"), PathBuf::from(from))];
    let root = ws.root();
    let of_windows = from("src/windows.rs");
    let reports = validate_moved_texts(gateway.addr(), &root, &edits, &[], &of_windows).await;
    let (unchecked, _) = unchecked_in(&reports.unwrap(), &root);
    assert_eq!(unchecked, ["src/win.rs"]);
    let of_used = from("src/used.rs");
    let reports = validate_moved_texts(gateway.addr(), &root, &edits, &[], &of_used).await;
    assert!(reports.is_err(), "that one was compiled: {reports:?}");
}

/// It was looked for at the new place, where there was nothing to compare with.
#[tokio::test]
async fn an_error_that_a_moved_file_has_today_is_not_one_of_the_change() {
    let ws = workspace();
    ws.write("src/used.rs", "broken\n");
    let gateway = gateway(&ws).await;
    let root = ws.root();
    let change = |text: &str| {
        [
            edit("src/lib.rs", "mod taken;\nfn old() {}\n"),
            edit("src/taken.rs", text),
        ]
    };
    let moved = [(PathBuf::from("src/taken.rs"), PathBuf::from("src/used.rs"))];
    for text in ["broken\n", "broken\n\n// and more\n"] {
        let edits = change(text);
        let reports = validate_moved_texts(gateway.addr(), &root, &edits, &[], &moved).await;
        let reports = reports.unwrap();
        assert_eq!(
            (reports[1].errors, reports[1].preexisting.len()),
            (0, 1),
            "{reports:?}"
        );
    }
    let edits = change("broken\n");
    let reports = validate_texts(gateway.addr(), &root, &edits, &[])
        .await
        .unwrap();
    assert_eq!(
        reports[1].errors, 1,
        "a file that is new has none of before"
    );
}

#[test]
fn a_note_names_a_few_files() {
    let files = |count: usize| (0..count).map(|n| format!("{n}.rs")).collect::<Vec<_>>();
    assert_eq!(note(&files(1), "Why"), "Not checked: 0.rs. Why");
    let many = note(&files(7), "Why");
    assert!(
        many.starts_with("Not checked: 0.rs, 1.rs, 2.rs, 3.rs, 4.rs and 2 more. "),
        "{many}"
    );
}
