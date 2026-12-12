/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What the Rust compile checks plan under each `[rust] runner` setting of `prod-code.toml`:
//! no key, `runner = "mitts"` and `runner = "cargo"`. The tests record the command the check
//! sends to the shadow run, as it is today; they do not set a contract for a different one.
//!
//! * `compile: true` in `code_validate_edit` and `code_validate_edits` plans through
//!   `compile_proposal`, which calls `plan_command_with` and never `RunConfig::finish`.
//! * `verify: "compile"` in the refactoring tools goes through `compile_gate` and
//!   `compile_check::check`, which writes its own `cargo check` argv.
//! * `code_diagnostics` reads no `compile` argument.

use crate::protocol::{McpContentItem, McpToolCallResult};
use crate::tools::analysis_handlers::handle_validate_edits;
use crate::tools::diagnostics_handler::handle_diagnostics;
use crate::tools::refactor_handlers::handle_extract_function;
use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const MANIFEST: &str = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const LIB: &str = "pub fn f() -> u32 {\n    1\n}\n";
const EDITED: &str = "pub fn f() -> u32 {\n    2\n}\n";
const TWICE: &str = "pub fn a(x: u32) -> u32 {\n    let y = x * 2;\n    y + 1\n}\n\npub fn b(x: u32) -> u32 {\n    let y = x * 2;\n    y\n}\n";
const TWICE_EXTRACTED: &str = "pub fn a(x: u32) -> u32 {\n    let y = fun_name(x);\n    y + 1\n}\n\nfn fun_name(x: u32) -> u32 {\n    let y = x * 2;\n    y\n}\n\npub fn b(x: u32) -> u32 {\n    let y = x * 2;\n    y\n}\n";

/// The three settings: nothing about a runner, `mitts`, and `cargo`.
const SETTINGS: [(&str, Option<&str>); 3] = [
    ("no runner key", None),
    ("runner = mitts", Some("[rust]\nrunner = \"mitts\"\n")),
    ("runner = cargo", Some("[rust]\nrunner = \"cargo\"\n")),
];

const PLANNED_COMPILE_TRUE: [&str; 5] = [
    "cargo",
    "check",
    "--workspace",
    "--all-targets",
    "--message-format=json",
];
const PLANNED_VERIFY_COMPILE: [&str; 5] = [
    "cargo",
    "check",
    "--workspace",
    "--all-targets",
    "--message-format=short",
];

fn text(result: &McpToolCallResult) -> String {
    result
        .content
        .iter()
        .map(|c| match c {
            McpContentItem::Text { text } => text.clone(),
        })
        .collect()
}

/// A Rust workspace in a real temp dir, with the `prod-code.toml` of the setting when it has one.
fn project(config: Option<&str>, lib: &str) -> Workspace {
    let ws = Workspace::new(&[("Cargo.toml", MANIFEST), ("src/lib.rs", lib)]);
    if let Some(config) = config {
        ws.write("prod-code.toml", config);
    }
    ws
}

type Shadow = Arc<Mutex<Vec<Value>>>;

/// A gateway that accepts every analyzer request and records the command of each shadow run.
async fn gateway(assist: Option<Value>) -> (ScriptedGateway, Shadow) {
    let shadow: Shadow = Arc::default();
    let seen = shadow.clone();
    let gw = ScriptedGateway::start(move |method, params| match method {
        "prod-code/shadow-run" => {
            seen.lock().unwrap().push(params["command"].clone());
            json!({ "exit_code": 0 })
        }
        "textDocument/diagnostic" => answers::no_diagnostics(),
        "prodCode/applyAssist" => assist.clone().unwrap_or(Value::Null),
        _ => Value::Null,
    })
    .await;
    (gw, shadow)
}

fn commands(shadow: &Shadow) -> Vec<Value> {
    shadow.lock().unwrap().clone()
}

#[tokio::test]
async fn compile_true_in_validate_edit_plans_cargo_check_under_every_setting() {
    for (name, config) in SETTINGS {
        let ws = project(config, LIB);
        let (gw, shadow) = gateway(None).await;
        let args = json!({ "path": "src/lib.rs", "new_text": EDITED, "compile": true });
        let done = handle_diagnostics(gw.addr(), &ws.root(), "code_validate_edit", &args)
            .await
            .unwrap();
        let report = text(&done);
        assert!(!done.is_error, "{name}: {report}");
        assert_eq!(commands(&shadow), [json!(PLANNED_COMPILE_TRUE)], "{name}");
        assert!(
            report.contains(&format!(
                "compiler: argv={}",
                serde_json::to_string(&PLANNED_COMPILE_TRUE).unwrap()
            )),
            "{name}: {report}"
        );
        assert!(!report.contains("mitts"), "{name}: {report}");
        assert_eq!(ws.read("src/lib.rs"), LIB, "{name}: nothing is written");
    }
}

#[tokio::test]
async fn compile_true_in_validate_edits_plans_cargo_check_under_every_setting() {
    for (name, config) in SETTINGS {
        let ws = project(config, LIB);
        let (gw, shadow) = gateway(None).await;
        let args = json!({
            "edits": [{ "path": "src/lib.rs", "new_text": EDITED }],
            "compile": true
        });
        let done = handle_validate_edits(gw.addr(), &ws.root(), &args)
            .await
            .unwrap();
        let report = text(&done);
        assert!(!done.is_error, "{name}: {report}");
        assert_eq!(commands(&shadow), [json!(PLANNED_COMPILE_TRUE)], "{name}");
        assert!(
            report.contains(&format!(
                "compiler: argv={}",
                serde_json::to_string(&PLANNED_COMPILE_TRUE).unwrap()
            )),
            "{name}: {report}"
        );
        assert!(!report.contains("mitts"), "{name}: {report}");
    }
}

#[tokio::test]
async fn code_diagnostics_reads_no_compile_argument_under_any_setting() {
    for (name, config) in SETTINGS {
        let ws = project(config, LIB);
        let (gw, shadow) = gateway(None).await;
        let args = json!({ "path": "src/lib.rs", "compile": true });
        let done = handle_diagnostics(gw.addr(), &ws.root(), "code_diagnostics", &args)
            .await
            .unwrap();
        assert!(!done.is_error, "{name}: {}", text(&done));
        assert!(commands(&shadow).is_empty(), "{name}: no compiler request");
        assert!(
            !text(&done).contains("compiler:"),
            "{name}: {}",
            text(&done)
        );
    }
}

#[tokio::test]
async fn verify_compile_in_the_refactoring_tools_plans_cargo_check_under_every_setting() {
    for (name, config) in SETTINGS {
        let ws = project(config, TWICE);
        let assist = answers::whole_file(&ws.path("src/lib.rs"), TWICE, TWICE_EXTRACTED);
        let (gw, shadow) = gateway(Some(assist)).await;
        let args = json!({ "path": "src/lib.rs", "line": 2, "character": 5,
            "end_line": 2, "end_character": 19, "name": "doubled", "apply": false,
            "duplicates": false, "verify": "compile" });
        let done = handle_extract_function(gw.addr(), &ws.root(), &args)
            .await
            .unwrap();
        let report = text(&done);
        assert!(!done.is_error, "{name}: {report}");
        assert_eq!(commands(&shadow), [json!(PLANNED_VERIFY_COMPILE)], "{name}");
        assert!(
            report.contains(
                "the compiler accepts the result too: `cargo check` in a shadow of the workspace"
            ),
            "{name}: {report}"
        );
        assert!(!report.contains("mitts"), "{name}: {report}");
        assert_eq!(
            ws.read("src/lib.rs"),
            TWICE,
            "{name}: a dry run writes nothing"
        );
    }
}
