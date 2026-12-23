/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! An edit that appends code keeps a non-Rust file's old errors in `preexisting`.

use std::path::Path;

use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use serde_json::{Value, json};

use super::{validate_text, validate_texts};

const TS: &str = "import { x } from \"not-installed\";\nexport function a() {\n  return x();\n}\n";
const PY: &str =
    "import not_installed\nfrom not_installed import b\nopen(1)\nnot_installed.run()\n";

/// An analyzer that flags lines by their text: a missing import, `open(1)`, an undefined name.
async fn analyzer() -> ScriptedGateway {
    let text = std::sync::Mutex::new(String::new());
    ScriptedGateway::start(move |method, params| {
        let mut text = text.lock().unwrap();
        if method == "textDocument/didOpen" {
            *text = params["textDocument"]["text"].as_str().unwrap().into();
        }
        if method != "textDocument/diagnostic" {
            return json!([]);
        }
        let items: Vec<Value> = text
            .lines()
            .enumerate()
            .filter_map(|(i, line)| {
                let (code, message) = if line.contains("not-installed")
                    || line.starts_with("import not_installed")
                    || line.starts_with("from not_installed")
                {
                    ("2307", "Cannot find module")
                } else if line.contains("open(") || line.contains("not_installed.run") {
                    ("old", "old problem")
                } else if line.contains("undefined_name") {
                    ("2304", "Cannot find name")
                } else {
                    return None;
                };
                Some(
                    json!({"severity": 1, "code": code, "message": message, "range": {
                    "start": {"line": i, "character": 0}, "end": {"line": i, "character": 1}}}),
                )
            })
            .collect();
        json!({"kind": "full", "items": items})
    })
    .await
}

fn counts(r: &crate::diagnostics::types::DiagnosticsReport) -> (usize, usize) {
    (r.items.len(), r.preexisting.len())
}

async fn check(file: &str, old: &str, new: &str) -> crate::diagnostics::types::DiagnosticsReport {
    let ws = Workspace::new(&[(file, old)]);
    let gateway = analyzer().await;
    validate_text(gateway.addr(), &ws.root(), Path::new(file), new)
        .await
        .unwrap()
}

#[tokio::test]
async fn appended_function_keeps_old_errors_preexisting() {
    let ts = format!("{TS}export function b() {{\n  return 2;\n}}\n");
    let r = check("m.ts", TS, &ts).await;
    assert_eq!(counts(&r), (0, 1), "{r:?}");
    assert!(r.ok());
    let py = format!("{PY}\ndef extra():\n    return 1\n");
    let r = check("m.py", PY, &py).await;
    assert_eq!(counts(&r), (0, 4), "{r:?}");
    assert!(r.ok());
}

#[tokio::test]
async fn batch_append_is_accepted() {
    let ws = Workspace::new(&[("m.ts", TS), ("m.py", PY)]);
    let gateway = analyzer().await;
    let edits = [
        ("m.ts".into(), format!("{TS}export const k = 1;\n")),
        ("m.py".into(), format!("{PY}k = 1\n")),
    ];
    let reports = validate_texts(gateway.addr(), &ws.root(), &edits, &[])
        .await
        .unwrap();
    assert!(reports.iter().all(|r| r.ok()), "{reports:?}");
    assert_eq!(
        reports.iter().map(|r| r.preexisting.len()).sum::<usize>(),
        5
    );
}

#[tokio::test]
async fn comment_at_top_still_keeps_old_errors_preexisting() {
    let r = check("m.ts", TS, &format!("// note\n{TS}")).await;
    assert_eq!(counts(&r), (0, 1), "{r:?}");
    let r = check("m.py", PY, &format!("# note\n{PY}")).await;
    assert_eq!(counts(&r), (0, 4), "{r:?}");
}

#[tokio::test]
async fn appended_new_error_stays_in_items() {
    let ts = format!("{TS}export function b() {{\n  return undefined_name();\n}}\n");
    let r = check("m.ts", TS, &ts).await;
    assert_eq!(counts(&r), (1, 1), "{r:?}");
    assert_eq!(r.items[0].message, "Cannot find name");
    assert!(!r.ok());
}

#[tokio::test]
async fn changed_error_line_stays_in_items() {
    let r = check("m.py", PY, &PY.replace("open(1)", "open(2)")).await;
    assert!(r.items.iter().any(|d| d.line == 3), "{r:?}");
    let new = format!("{}extra = 1\n", PY.replace("open(1)", "open(2)"));
    let r = check("m.py", PY, &new).await;
    assert!(r.items.iter().any(|d| d.line == 3), "{r:?}");
}

#[tokio::test]
async fn duplicated_import_is_one_new_error() {
    let new = format!("{TS}import {{ x }} from \"not-installed\";\n");
    let r = check("m.ts", TS, &new).await;
    assert_eq!(counts(&r), (1, 1), "{r:?}");
    assert_eq!(r.items[0].line, 5);
}

#[tokio::test]
async fn unedited_checked_file_keeps_its_own_result() {
    let ws = Workspace::new(&[("m.ts", TS), ("c.ts", TS)]);
    let gateway = analyzer().await;
    let edits = [("m.ts".into(), format!("{TS}export const k = 1;\n"))];
    let reports = validate_texts(gateway.addr(), &ws.root(), &edits, &["c.ts".into()])
        .await
        .unwrap();
    let caller = reports.iter().find(|r| r.file == "c.ts").unwrap();
    assert_eq!(counts(caller), (0, 1), "{caller:?}");
}

#[tokio::test]
async fn rust_append_is_unchanged() {
    let old = "fn a() { gone() }\n";
    let ws = Workspace::new(&[("a.rs", old)]);
    let gateway = ScriptedGateway::start(|method, _| {
        if method == "textDocument/diagnostic" {
            return answers::error_at(1, 10, "E0425", "cannot find function `gone`");
        }
        json!([])
    })
    .await;
    let new = format!("{old}fn b() {{}}\n");
    let r = validate_text(gateway.addr(), &ws.root(), Path::new("a.rs"), &new)
        .await
        .unwrap();
    assert_eq!(counts(&r), (0, 1), "{r:?}");
}

#[tokio::test]
async fn commented_bracket_does_not_close_scope() {
    // `// }` inside a comment leaves `f` open: appended code may land in its scope.
    let old = "import { x } from \"not-installed\";\nfunction f() { // }\n  x();\n";
    let new = format!("{old}  var x = 2;\n}}\n");
    let r = check("m.ts", old, &new).await;
    assert_eq!(counts(&r).1, 0, "{r:?}");
    assert!(!r.ok());
}

#[tokio::test]
async fn indented_python_append_is_not_proven_outside_scope() {
    let old = "import not_installed\ndef f():\n    open(1)\n";
    let r = check("m.py", old, &format!("{old}    y = 2\n")).await;
    assert_eq!(counts(&r).1, 0, "{r:?}");
    let r = check("m.py", old, &format!("{old}y = 2\n")).await;
    assert_eq!(counts(&r), (0, 2), "{r:?}");
}

#[tokio::test]
async fn python_comment_does_not_dedent_appended_body() {
    let old = "import not_installed\ndef f():\n    open(1)\n";
    let r = check("m.py", old, &format!("{old}# note\n    x = 2\n")).await;
    assert_eq!(counts(&r).1, 0, "{r:?}");
}

#[tokio::test]
async fn mixed_brackets_do_not_certify_closed_scope() {
    let old = "import { x } from \"not-installed\";\nfunction f() ]{\n  x();\n";
    let r = check("m.ts", old, &format!("{old}  let x = 1;\n}}\n")).await;
    assert_eq!(counts(&r).1, 0, "{r:?}");
}

#[tokio::test]
async fn regex_literal_does_not_certify_closed_scope() {
    let old = "import { x } from \"not-installed\";\nconst r = /}/;\nfunction f() {\n  x();\n";
    let r = check("m.ts", old, &format!("{old}  let x = 1;\n}}\n")).await;
    assert_eq!(counts(&r).1, 0, "{r:?}");
}

#[tokio::test]
async fn end_terminated_language_append_is_not_certified() {
    let old = "require 'x'\ndef f\n  foo\n";
    let r = check("m.rb", old, &format!("{old}  foo = 1\nend\n")).await;
    assert_eq!(counts(&r).1, 0, "{r:?}");
}
