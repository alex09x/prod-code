/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

use super::super::validate_texts_interactive;
use crate::diagnostics::DiagnosticsReport;

const CART: &str =
    "from prices import line_total\n\n\ndef total(p, c):\n    return line_total(p, c)\n";
const PRICES: &str = "def line_total(p, c):\n    return p * c\n";

fn range(line: u32, from: u32, to: u32) -> Value {
    json!({"start": {"line": line, "character": from}, "end": {"line": line, "character": to}})
}

/// Checks `cart.py` with `other` beside it. The language server misses the import, and the
/// shadow run answers with `shadow`. Returns the reports and the shadow requests.
async fn validate(other: &str, shadow: Value) -> (Vec<DiagnosticsReport>, Vec<Value>) {
    let ws = Workspace::new(&[
        ("shop/pyproject.toml", "[project]\nname = \"shop\"\n"),
        ("shop/cart.py", "def total(p, c):\n    return p + c\n"),
        ("shop/known.py", "RATE = 1\n"),
    ]);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let gateway = ScriptedGateway::start({
        let asked = Arc::clone(&asked);
        move |method, params| match method {
            "prod-code/shadow-run" => {
                asked.lock().unwrap().push(params.clone());
                shadow.clone()
            }
            "textDocument/diagnostic"
                if params.to_string().contains("cart.py") && asked.lock().unwrap().is_empty() =>
            {
                let message = "Import \"prices\" could not be resolved";
                answers::error_at(1, 6, "reportMissingImports", message)
            }
            "textDocument/diagnostic" => answers::no_diagnostics(),
            _ => json!([]),
        }
    })
    .await;
    let edits = [
        ("shop/cart.py".into(), CART.into()),
        (other.into(), PRICES.into()),
    ];
    let reports = validate_texts_interactive(gateway.addr(), &ws.root(), &edits, &[])
        .await
        .unwrap();
    assert!(!ws.path("shop/prices.py").exists());
    let asked = asked.lock().unwrap().clone();
    (reports, asked)
}

fn pyright(diagnostics: Value) -> Value {
    let report = json!({"generalDiagnostics": diagnostics, "summary": {"filesAnalyzed": 2}});
    json!({"exit_code": 1, "output": format!("a notice\n{report}\n")})
}

/// The exact proposal of #2381: the command line, run over all proposed files, has the last word.
/// It finds the module, and what it says of the values from it is reported.
#[tokio::test]
async fn a_module_the_proposal_creates_is_found() {
    let (reports, asked) = validate("shop/prices.py", pyright(json!([]))).await;
    assert!(
        reports.iter().all(|r| r.ok() && r.items.is_empty()),
        "{reports:?}"
    );
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["subdir"], "shop");
    let command = asked[0]["command"].as_array().unwrap();
    assert_eq!(command[4..], [json!("./cart.py"), json!("./prices.py")]);
    let files = asked[0]["hypotheses"][0]["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[1]["relative_path"], "shop/prices.py");

    let wrong = json!([
        {"file": "/node/w/shop/cart.py", "severity": "error", "rule": "reportCallIssue",
         "message": "Argument missing for parameter \"c\"", "range": range(4, 11, 24)},
        {"file": "/node/w/shop/cart.py", "severity": "warning", "message": "about the file"},
        {"file": "/node/w/shop/elsewhere.py", "severity": "error", "message": "not asked for",
         "range": range(0, 0, 1)},
    ]);
    let (reports, _) = validate("shop/prices.py", pyright(wrong)).await;
    assert_eq!((reports[0].errors, reports[1].errors), (1, 0));
    assert_eq!((reports[0].items[1].line, reports[0].items[1].col), (1, 1));
    let item = &reports[0].items[0];
    assert_eq!(item.code.as_deref(), Some("reportCallIssue"));
    assert_eq!((item.line, item.col), (5, 12));
}

/// Without an answer the import is neither an error of the proposal nor accepted.
#[tokio::test]
async fn an_import_that_cannot_be_checked_again_is_no_verdict() {
    for shadow in [
        json!({"error": "no overlay on this node"}),
        json!({"exit_code": 127, "output": "sh: pyright: not found"}),
        // Only its end came back.
        json!({"exit_code": 1, "output": "{\"file\": \"cart.py\"}]}", "output_len": 64 << 20}),
        json!({"exit_code": 0, "output": "{\"generalDiagnostics\": [], \"summary\": {\"filesAnalyzed\": 0}}"}),
    ] {
        let (reports, asked) = validate("shop/prices.py", shadow).await;
        assert_eq!(asked.len(), 1);
        let codes: Vec<_> = reports[0].items.iter().map(|i| i.code.as_deref()).collect();
        assert_eq!(codes, [Some("prod-code-validation-incomplete")]);
        assert!(reports[0].items[0].message.contains("not checked"));
        assert!(reports[1].ok());
    }
}

/// A module that nobody creates is missing, and no second check runs for it.
#[tokio::test]
async fn an_import_of_a_missing_module_stays_an_error() {
    for other in ["shop/known.py", "shop/discounts.py"] {
        let (reports, asked) = validate(other, pyright(json!([]))).await;
        assert!(asked.is_empty(), "{asked:?}");
        let item = &reports[0].items[0];
        assert_eq!(item.code.as_deref(), Some("reportMissingImports"));
        assert_eq!(reports[0].errors, 1);
    }
}
