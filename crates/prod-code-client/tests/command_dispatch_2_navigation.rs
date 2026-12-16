/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use prod_code_testkit::{ScriptedGateway, Workspace};
use serde_json::{Value, json};
use std::process::Output;

#[tokio::test]
async fn rust_batch_location_only_keeps_the_resolved_type_positions() {
    use prod_code_testkit::answers;

    let ws = Workspace::new(&[
        ("Cargo.toml", "[package]\nname='sample'\nversion='0.1.0'\n"),
        ("src/lib.rs", "pub struct Record;\npub enum Kind { Item }\n"),
    ]);
    let file = ws.path("src/lib.rs");
    let gateway = ScriptedGateway::start(move |method, params| match method {
        "workspace/symbol" if params["query"] == "Kind" => {
            json!([answers::symbol("Kind", 10, &file, 2, 10)])
        }
        "workspace/symbol" => json!([answers::symbol("Record", 23, &file, 1, 12)]),
        _ => json!([]),
    })
    .await;
    let out = cli(
        &ws,
        &gateway,
        &["def", "--no-body", "--symbol", "Record", "--symbol", "Kind"],
    )
    .await;
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(
        text.contains("lib.rs:1:12") && text.contains("lib.rs:2:10"),
        "{text}"
    );
    assert!(!text.contains("pub struct") && !text.contains("pub enum"));
}

#[tokio::test]
async fn rust_batch_can_answer_both_types_while_the_index_loads() {
    let ws = Workspace::new(&[
        ("Cargo.toml", "[package]\nname='cold'\nversion='0.1.0'\n"),
        (
            "src/lib.rs",
            "pub struct ResolvedDefinition;\npub enum DefKind { Impl, Other }\n",
        ),
        (
            "src/usage.rs",
            "fn check(k: DefKind) { let DefKind::Impl = k else { return }; }\n",
        ),
    ]);
    let gateway = ScriptedGateway::start(|method, _| match method {
        "workspace/symbol" | "textDocument/definition" | "textDocument/documentSymbol" => {
            json!({"prod-code/no-response": true})
        }
        _ => json!([]),
    })
    .await;
    let out = cli(
        &ws,
        &gateway,
        &[
            "def",
            "--symbol",
            "ResolvedDefinition",
            "--symbol",
            "DefKind",
        ],
    )
    .await;
    let text = stdout(&out);
    assert!(out.status.success(), "{text} {}", stderr(&out));
    assert!(
        text.contains("1 | pub struct ResolvedDefinition;"),
        "{text}"
    );
    assert!(text.contains("2 | pub enum DefKind"), "{text}");
}

#[tokio::test]
async fn impact_ci_skips_execution_when_no_function_changed() {
    let ws = workspace();
    let gateway = ScriptedGateway::start(|_, _| json!([])).await;
    let output = cli(&ws, &gateway, &["impact", "--ci", "--json"]).await;
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let text = stdout(&output);
    let (report, decision) = text.split_once("\n[prod-code impact --ci] ").unwrap();
    assert_eq!(decision, "no function changed\n");
    let report: Value = serde_json::from_str(report).unwrap();
    assert_eq!(report["changed"], json!([]));
    assert_eq!(gateway.calls(), 0);
}

fn workspace() -> Workspace {
    Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname=\"sample\"\nversion=\"0.1.0\"\nedition=\"2024\"\n",
        ),
        // Keep the CRLF bytes across the change of HOME in cli(), even when
        // the user's global Git settings normalize text on commit.
        (".gitattributes", "src/lib.rs -text\n"),
        ("src/lib.rs", "pub fn sample() {}\r\n"),
    ])
}
async fn cli(ws: &Workspace, gateway: &ScriptedGateway, args: &[&str]) -> Output {
    tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .arg("-r")
        .arg(gateway.addr().to_string())
        .args(args)
        .env("HOME", ws.root())
        .current_dir(ws.root())
        .output()
        .await
        .unwrap()
}
fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}
fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

#[tokio::test]
async fn dataflow_slice_without_declaration_refuses_absolute_target() {
    let ws = workspace();
    let gateway = ScriptedGateway::start(|_, _| json!([])).await;
    let target = ws.path("src/lib.rs");
    let output = cli(
        &ws,
        &gateway,
        &[
            "slice",
            target.to_str().unwrap(),
            "--line",
            "1",
            "--dataflow",
        ],
    )
    .await;
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "");
    assert!(
        stderr(&output).contains("Error: no declaration at src/lib.rs:1\n"),
        "{}",
        stderr(&output)
    );
}
#[tokio::test]
async fn outline_refuses_empty_file_and_directory_answers() {
    let ws = workspace();
    let gateway = ScriptedGateway::start(|_, _| json!([])).await;
    for path in ["src/lib.rs", "src"] {
        let output = cli(&ws, &gateway, &["outline", path]).await;
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(stdout(&output), "");
        assert!(
            stderr(&output).contains(&format!("no outline symbols found for {path}\n")),
            "{}",
            stderr(&output)
        );
    }
}
#[tokio::test]
async fn source_without_context_preserves_unicode_and_crlf() {
    let ws = workspace();
    let gateway = ScriptedGateway::start(|method, _| {
        if method == "prod-code/readFile" {
            json!("λ first\r\nsecond\r\n")
        } else {
            Value::Null
        }
    })
    .await;
    let output = cli(&ws, &gateway, &["source", "/virtual/source.rs"]).await;
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "λ first\r\nsecond\r\n");
}
#[tokio::test]
async fn prune_empty_checkout_patch_and_json() {
    let ws = Workspace::new(&[(
        "Cargo.toml",
        "[package]\nname=\"sample\"\nversion=\"0.1.0\"\nedition=\"2024\"\n",
    )]);
    let gateway = ScriptedGateway::start(|_, _| json!([])).await;
    let output = cli(&ws, &gateway, &["prune", "--patch"]).await;
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "nothing to patch; 0 orphans found\n");
    let output = cli(&ws, &gateway, &["prune", "--json"]).await;
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let report: Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(report["diagnostics"], json!([]));
}
