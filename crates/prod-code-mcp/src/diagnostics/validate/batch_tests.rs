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
use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use serde_json::json;
use std::path::PathBuf;

#[tokio::test]
async fn runtime_paths_2_batch_mixed_engines_preserve_edit_and_caller_order() {
    let files = [
        ("a.rs", "fn a() {}"),
        ("a.json", "{}"),
        ("a.py", "x = 1"),
        ("a.md", "# A\n"),
        ("a.xml", "<root/>"),
        ("b.rs", "fn b() {}"),
        ("b.json", "[]"),
        ("b.py", "y = 2"),
        ("b.md", "# B\n"),
        ("b.xml", "<root/>"),
    ];
    let ws = Workspace::new(&files);
    let gateway = ScriptedGateway::start(|method, _| {
        if method == "textDocument/diagnostic" {
            answers::no_diagnostics()
        } else {
            serde_json::json!([])
        }
    })
    .await;
    let edits: Vec<_> = files[..5]
        .iter()
        .map(|(p, t)| (PathBuf::from(p), t.to_string()))
        .collect();
    let also: Vec<_> = files[5..].iter().map(|(p, _)| PathBuf::from(p)).collect();
    let progress = ValidationProgress::new(10);
    let reports = validate_texts_interactive_with_progress(
        gateway.addr(),
        &ws.root(),
        &edits,
        &also,
        progress.clone(),
    )
    .await
    .unwrap();
    assert_eq!(
        reports
            .iter()
            .map(|r| (r.file.as_str(), r.errors, r.warnings, r.items.len()))
            .collect::<Vec<_>>(),
        files.iter().map(|(p, _)| (*p, 0, 0, 0)).collect::<Vec<_>>()
    );
    assert_eq!(progress.snapshot().1, 10);
    for (path, original) in files {
        assert_eq!(std::fs::read_to_string(ws.path(path)).unwrap(), original);
    }
}

/// A second import of a name ends the compile, and a refactoring told of a file that was not
/// checked. The error was in another one.
#[tokio::test]
async fn an_error_is_told_when_the_compiler_stops_at_it() {
    let files = ["src/a.rs", "src/b.rs", "src/c.rs"];
    let ws = Workspace::new(&files.map(|file| (file, "")));
    let edits = files.map(|file| (PathBuf::from(file), "use a::b;\n".to_string()));
    let check = async |bad: &'static str| {
        let gateway = ScriptedGateway::start(move |method, params| {
            let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
            match method {
                "textDocument/diagnostic" if uri.ends_with(bad) => {
                    answers::error_at(1, 5, "E0252", "the name `b` is defined multiple times")
                }
                "textDocument/diagnostic" => {
                    answers::failure(r#"no diagnostics (notChecked) {"detail":"notChecked"}"#)
                }
                _ => json!([]),
            }
        })
        .await;
        validate_texts(gateway.addr(), &ws.root(), &edits, &[]).await
    };
    let reports = check("src/b.rs").await.unwrap();
    let told = reports.iter().flat_map(|report| &report.items);
    assert_eq!(
        told.map(|item| item.message.as_str()).collect::<Vec<_>>(),
        [
            "not checked, for the compiler stops at the other errors: src/a.rs, src/c.rs",
            "the name `b` is defined multiple times",
        ]
    );
    let errors: Vec<usize> = reports.iter().map(|report| report.errors).collect();
    assert_eq!(errors, [1, 1, 0]);
    let nothing = check("none.rs").await.unwrap_err().to_string();
    assert!(nothing.contains("src/a.rs was not validated"), "{nothing}");
}

/// The first step of a move left an import in the library without a use, which `deny(warnings)` makes
/// an error, and the next one takes it out. Rust Intelligence 0.7.0 does not compile the test before
/// that, and the move was refused as not checked.
#[tokio::test]
async fn an_error_of_the_library_is_told_when_its_test_is_not_compiled() {
    let (library, test) = ("src/lib.rs", "tests/t.rs");
    let ws = Workspace::new(&[
        ("Cargo.toml", "[package]\nname = \"shop\"\n"),
        (library, "pub fn a() {}\n"),
        (test, "fn b() {}\n"),
    ]);
    let edits = [
        (library, "use std::fmt;\npub fn a() {}\n"),
        (test, "fn c() {}\n"),
    ];
    // Each session has its own texts: the saved ones, or those of the change.
    let is_changed = std::sync::atomic::AtomicBool::new(false);
    let gateway = ScriptedGateway::start(move |method, params| {
        use std::sync::atomic::Ordering::SeqCst;
        let document = &params["textDocument"];
        let uri = document["uri"].as_str().unwrap_or_default();
        let clean = json!({ "kind": "full", "items": [] });
        match method {
            "textDocument/didOpen" => {
                let text = document["text"].as_str().unwrap_or_default();
                is_changed.store(edits.iter().any(|(_, new)| *new == text), SeqCst);
                json!([])
            }
            "textDocument/diagnostic" if !is_changed.load(SeqCst) => clean,
            "textDocument/diagnostic" if uri.ends_with(library) => {
                answers::error_at(1, 5, "unused_imports", "unused import: `std::fmt`")
            }
            "textDocument/diagnostic" => answers::failure(
                "the index has no data for the test `t` of shop (shop does not compile), and the \
                 compiler does not get to this file",
            ),
            _ => json!([]),
        }
    })
    .await;
    let edits = edits.map(|(file, text)| (ws.path(file), text.to_string()));
    let reports = validate_texts(gateway.addr(), &ws.root(), &edits, &[]).await;
    let reports = reports.expect("the error of the library says what is wrong");
    let told = reports.iter().flat_map(|report| &report.items);
    assert_eq!(
        told.map(|item| item.message.as_str()).collect::<Vec<_>>(),
        [
            "unused import: `std::fmt`",
            "not checked, for the compiler stops at the other errors: tests/t.rs",
        ]
    );
}

#[tokio::test]
async fn runtime_paths_2_batch_parser_only_empty_and_refusals() {
    let ws = Workspace::new(&[("caller.json", "[]")]);
    let remote = "127.0.0.1:1".parse().unwrap();
    assert_eq!(
        validate_texts(remote, &ws.root(), &[], &[])
            .await
            .unwrap()
            .len(),
        0
    );
    let edits = [(PathBuf::from("new.json"), "{\"x\":1}".into())];
    let reports = validate_texts_interactive(remote, &ws.root(), &edits, &[ws.path("caller.json")])
        .await
        .unwrap();
    assert_eq!(
        reports
            .iter()
            .map(|r| (r.file.as_str(), r.errors, r.items.len()))
            .collect::<Vec<_>>(),
        [("new.json", 0, 0), ("caller.json", 0, 0)]
    );
    let missing = ws.path("missing.json");
    let error = validate_texts(remote, &ws.root(), &edits, std::slice::from_ref(&missing))
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.starts_with(&format!(
            "cannot read {}, which the change must be checked against; nothing was validated:",
            missing.display()
        )),
        "{error}"
    );
    let unsupported = validate_texts(
        remote,
        &ws.root(),
        &[("photo.png".into(), String::new())],
        &[],
    )
    .await
    .unwrap_err();
    assert!(
        unsupported.to_string().contains("photo.png"),
        "{unsupported}"
    );
}
