/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `prod-code dead-code` says on stderr which targets the index has no data for: an item listed
//! as unreferenced may be used there (#2411). Its report on stdout stays as it is.

use prod_code_protocol::readiness::{Busy, NotIndexed};
use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use serde_json::{Value, json};

async fn dead_code(lacking: Option<NotIndexed>, args: &[&str]) -> (String, String) {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"b\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("src/lib.rs", "fn lonely() {}\n"),
    ]);
    let gateway = ScriptedGateway::start(move |method, params| match method {
        "textDocument/documentSymbol" => {
            json!([answers::document_symbol("lonely", 12, 1, 1, 4)])
        }
        "textDocument/references" => json!([]),
        "prod-code/busy" if params["method"] == "textDocument/references" => lacking
            .clone()
            .map_or(Value::Null, |lacking| json!(Busy::not_indexed(lacking))),
        _ => Value::Null,
    })
    .await;
    let home = tempfile::tempdir().unwrap();
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .arg("dead-code")
        .args(args)
        .current_dir(ws.root())
        .env("HOME", home.path())
        .env("PROD_CODE_REMOTE", gateway.addr().to_string())
        .env_remove("PROD_CODE_PIN_NODE")
        .output()
        .await
        .unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    assert!(output.status.success(), "{}", text(&output.stderr));
    (text(&output.stdout), text(&output.stderr))
}

#[tokio::test]
async fn the_scan_names_the_targets_it_could_not_look_into() {
    let lacking = NotIndexed {
        targets: "the unit tests of `b` of b (a does not compile)".to_string(),
        mendable: true,
        left: None,
    };
    let (report, warning) = dead_code(Some(lacking.clone()), &[]).await;
    assert!(report.contains("lonely"), "{report}");
    assert!(
        warning.contains("no data for the unit tests of `b` of b (a does not compile)"),
        "{warning}"
    );
    assert!(warning.contains("`prod-code grep`"), "{warning}");

    let (json, warning) = dead_code(Some(lacking), &["--json"]).await;
    serde_json::from_str::<Value>(&json).expect("stdout holds the report alone");
    assert!(warning.contains("no data for"), "{warning}");

    let (report, warning) = dead_code(None, &[]).await;
    assert!(report.contains("lonely"), "{report}");
    assert!(!warning.contains("no data for"), "{warning}");
}
