/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `resolve_symbol` end to end for `crate::outer::Kind::of` (#2148): the type lookup through the
//! outline of the declaring file, and the name search that runs when the outline has no answer.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use serde_json::{Value, json};

use crate::tools::symbols::resolve_symbol;

const KIND: &str = "pub enum Kind { A }\nimpl Kind {\n    pub fn of() {}\n}\n";
const DECLARING: [&str; 5] = [
    "src/outer/inner.rs",
    "src/other.rs",
    "src/renamed/inner.rs",
    "src/globbed/inner.rs",
    "src/grouped/inner.rs",
];

fn workspace() -> Workspace {
    let mut files = vec![
        (
            "Cargo.toml",
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "pub mod outer;\npub mod other;\npub mod renamed;\npub mod globbed;\npub mod grouped;\n",
        ),
        ("src/outer.rs", "pub mod inner;\npub use inner::Kind;\n"),
        (
            "src/renamed.rs",
            "pub mod inner;\npub use inner::Kind as Other;\n",
        ),
        ("src/globbed.rs", "pub mod inner;\npub use inner::*;\n"),
        (
            "src/grouped.rs",
            "pub mod inner;\npub mod sibling;\npub use {inner::Other, sibling::Kind};\n",
        ),
    ];
    files.extend(DECLARING.map(|path| (path, KIND)));
    Workspace::new(&files)
}

/// An analyzer that lists `Kind` and its `of` in every declaring file, and answers the outline of
/// each file only while `outline` is set.
async fn gateway(ws: &Workspace, outline: Arc<AtomicBool>) -> ScriptedGateway {
    let root = ws.root();
    ScriptedGateway::start(move |method, params| match method {
        "workspace/symbol" => {
            let at = |name: &str, kind, line, col| {
                DECLARING
                    .iter()
                    .map(|file| {
                        let mut hit = answers::symbol(name, kind, &root.join(file), line, col);
                        hit["containerName"] = json!(if name == "of" { "Kind" } else { "" });
                        hit
                    })
                    .collect::<Vec<Value>>()
            };
            match params["query"].as_str() {
                Some("Kind") => json!(at("Kind", 10, 1, 10)),
                Some("of") => json!(at("of", 6, 3, 12)),
                _ => json!([]),
            }
        }
        "textDocument/documentSymbol" if outline.load(Ordering::SeqCst) => json!([
            answers::document_symbol("Kind", 10, 1, 1, 10),
            answers::nested(
                answers::document_symbol("impl Kind", 5, 2, 4, 1),
                vec![answers::document_symbol("of", 6, 3, 3, 12)]
            ),
        ]),
        "textDocument/documentSymbol" => json!([]),
        _ => Value::Null,
    })
    .await
}

async fn answer(ws: &Workspace, gateway: &ScriptedGateway, symbol: &str) -> Result<String, String> {
    let root = ws.root();
    resolve_symbol(gateway.addr(), &root, symbol, None)
        .await
        .map(|hit| {
            format!(
                "{}:{}",
                hit.path.strip_prefix(&root).unwrap().display(),
                hit.line
            )
        })
        .map_err(|error| format!("{error:#}"))
}

#[tokio::test]
async fn a_member_resolves_through_the_re_export_of_its_owner() {
    let ws = workspace();
    for outline in [true, false] {
        let gateway = gateway(&ws, Arc::new(AtomicBool::new(outline))).await;
        for symbol in ["crate::outer::Kind::of", "outer::Kind::of"] {
            let found = answer(&ws, &gateway, symbol).await;
            assert_eq!(
                found,
                Ok("src/outer/inner.rs:3".to_string()),
                "{symbol} {outline}"
            );
        }
        // The real module of the other `Kind` answers with that one's function.
        let other = answer(&ws, &gateway, "crate::other::Kind::of").await;
        assert_eq!(other, Ok("src/other.rs:3".to_string()), "{outline}");
        let inner = answer(&ws, &gateway, "crate::outer::inner::Kind::of").await;
        assert_eq!(inner, Ok("src/outer/inner.rs:3".to_string()), "{outline}");
    }
}

#[tokio::test]
async fn a_bare_owner_stays_ambiguous_with_every_function_listed() {
    let ws = workspace();
    for outline in [true, false] {
        let gateway = gateway(&ws, Arc::new(AtomicBool::new(outline))).await;
        let error = answer(&ws, &gateway, "Kind::of").await.unwrap_err();
        for file in DECLARING {
            assert!(error.contains(file), "{file} missing: {error}");
        }
    }
}

#[tokio::test]
async fn a_renamed_glob_or_other_path_re_export_is_not_followed() {
    let ws = workspace();
    for outline in [true, false] {
        let gateway = gateway(&ws, Arc::new(AtomicBool::new(outline))).await;
        for module in ["renamed", "globbed", "grouped"] {
            let symbol = format!("crate::{module}::Kind::of");
            let error = answer(&ws, &gateway, &symbol).await;
            assert!(
                error.as_ref().is_err_and(|e| e.contains("no symbol named")),
                "{symbol} {outline}: {error:?}"
            );
        }
    }
}
