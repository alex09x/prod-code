/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! #2390: an edit that adds code is not blamed for the errors the file had.

use super::*;

/// An error for every line that imports or calls what is not there.
fn diagnose(text: &str, code: &str) -> Value {
    let items: Vec<Value> = text
        .lines()
        .enumerate()
        .filter_map(|(line, row)| {
            let col = row
                .find("not-installed")
                .or_else(|| row.find("not_installed"))
                .or_else(|| row.find("absent"))?;
            let error = answers::error_at(line as u32 + 1, col as u32 + 1, code, "not found");
            Some(error["items"][0].clone())
        })
        .collect();
    json!({"kind": "full", "items": items})
}

#[tokio::test]
async fn an_added_function_leaves_the_old_errors_in_preexisting() {
    for (path, code, before, added) in [
        (
            "demo.ts",
            "2307",
            "import { open } from \"not-installed\";\n\nexport function one() {\n  return open(1);\n}\n",
            "export function two() {\n  return 2;\n}\n",
        ),
        (
            "demo.py",
            "reportMissingImports",
            "import not_installed\n\n\ndef one():\n    return not_installed.open(1)\n",
            "\n\ndef two():\n    return 2\n",
        ),
        (
            "demo.go",
            "BrokenImport",
            "package demo\n\nimport \"not-installed\"\n\nfunc One() int {\n\treturn absent.Open(1)\n}\n",
            "\nfunc Two() int {\n\treturn 2\n}\n",
        ),
    ] {
        let old = diagnose(before, code)["items"].as_array().unwrap().len();
        let ws = Workspace::new(&[(path, before)]);
        let gw = gateway_for(&ws, path, move |text| diagnose(text, code)).await;
        let after = format!("{before}{added}");

        let report = validate_text(gw.addr(), &ws.root(), &ws.path(path), &after)
            .await
            .unwrap();
        assert!(report.ok(), "{path}: {report:?}");
        assert_eq!(report.preexisting.len(), old, "{path}");

        let public = execute_tool(
            gw.addr(),
            &ws.root(),
            "code_validate_edits",
            json!({"edits": [{"path": path, "new_text": after}]}),
        )
        .await
        .unwrap();
        assert!(!public.is_error, "{path}: {public:?}");

        let preview = execute_tool(
            gw.addr(),
            &ws.root(),
            "code_workflow",
            json!({"structured": true, "timeout_ms": 60_000, "steps": [
                {"id": "p", "tool": "preview", "args": {"validate": true, "edits": [
                    {"op": "append", "path": path, "text": added}
                ]}}
            ]}),
        )
        .await
        .unwrap();
        let report = preview.structured_content.expect("a structured report");
        let value = &report["steps"][0]["value"];
        assert_eq!(value["validation"]["accepted"], json!(true), "{report}");

        // An added function with an error of its own is refused for that one only.
        let wrong = after.replace("return 2", "return absent");
        let report = validate_text(gw.addr(), &ws.root(), &ws.path(path), &wrong)
            .await
            .unwrap();
        assert_eq!(
            (report.errors, report.preexisting.len()),
            (1, old),
            "{path}"
        );
        assert!(report.items[0].line as usize > before.lines().count());
        assert_eq!(ws.read(path), before);
    }
}
