/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `prod-code refs` and `prod-code callers`, run in the main checkout for a file of a Git
//! worktree inside it, print that worktree's uses (#2402). They printed none. The binary is
//! spawned against a scripted gateway that answers with the file it was asked about.

use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use serde_json::{Value, json};
use std::path::Path;

const PROBE: &str =
    "export function probe() {\n  return 1;\n}\nexport function user() {\n  return probe();\n}\n";

/// The declaration at 1:17 and the call at 5:10, both in the file the request names.
fn answer(method: &str, params: &Value) -> Value {
    let asked = params["textDocument"]["uri"].clone();
    let at = |line: u32, from: u32, to: u32| {
        json!({
            "start": { "line": line, "character": from },
            "end": { "line": line, "character": to }
        })
    };
    let function = |name: &str, uri: &Value, line: u32, end: u32| {
        json!({
            "name": name,
            "kind": 12,
            "uri": uri,
            "range": { "start": { "line": line, "character": 0 }, "end": { "line": end, "character": 1 } },
            "selectionRange": at(line, 16, 16 + name.len() as u32)
        })
    };
    match method {
        "textDocument/references" => json!([
            { "uri": asked, "range": at(0, 16, 21) },
            { "uri": asked, "range": at(4, 9, 14) }
        ]),
        "textDocument/prepareCallHierarchy" => json!([function("probe", &asked, 0, 2)]),
        "callHierarchy/incomingCalls" => {
            let from = function("user", &params["item"]["uri"], 3, 5);
            json!([{ "from": from, "fromRanges": [at(4, 9, 14)] }])
        }
        "textDocument/documentSymbol" => json!([
            answers::document_symbol("probe", 12, 1, 3, 17),
            answers::document_symbol("user", 12, 4, 6, 17)
        ]),
        _ => Value::Null,
    }
}

fn git(dir: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git runs");
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

#[tokio::test]
async fn refs_and_callers_of_a_nested_worktree_run_in_it() {
    let ws = Workspace::new(&[
        ("package.json", "{ \"name\": \"fixture\" }\n"),
        ("tsconfig.json", "{ \"include\": [\"src\"] }\n"),
        ("src/probe.ts", PROBE),
    ]);
    let root = ws.root();
    let home = tempfile::Builder::new()
        .prefix("nestedhome")
        .tempdir()
        .expect("home");
    for place in ["A", ".claude/worktrees/D"] {
        git(&root, &["worktree", "add", "-q", "--detach", place]);
        let tree = root.join(place);
        let gateway = ScriptedGateway::start(answer).await;
        let absolute = tree.join("src/probe.ts").to_string_lossy().into_owned();
        for path in [absolute, format!("{place}/src/probe.ts")] {
            for (command, used) in [("refs", "src/probe.ts:5"), ("callers", "call sites: 5:10")] {
                let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"))
                    .arg("--remote")
                    .arg(gateway.addr().to_string())
                    .args([command, &path, "1", "17"])
                    .env("PROD_CODE_REMOTE", gateway.addr().to_string())
                    .env("HOME", home.path())
                    .current_dir(&root)
                    .output()
                    .await
                    .expect("run prod-code");
                let stdout = String::from_utf8_lossy(&out.stdout);
                let stderr = String::from_utf8_lossy(&out.stderr);
                let said = format!("{command} {path}\n{stdout}\n--- stderr\n{stderr}");
                assert!(out.status.success(), "{said}");
                assert!(stdout.contains(used), "{said}");
                assert!(stdout.contains(&format!("{place}/src/probe.ts")), "{said}");
                assert!(
                    stderr.contains(&format!("answered in the Git worktree {place},")),
                    "{said}"
                );
            }
        }
    }
}
