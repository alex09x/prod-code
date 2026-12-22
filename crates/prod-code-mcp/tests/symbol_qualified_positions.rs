/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A qualified lookup verifies the indexed position against the current source (#1420): a
//! stale `run` where the source now says `runner` is not accepted, and the column it answers
//! is in UTF-16 code units, as LSP counts, after supplementary characters too. A declaration that
//! moved since the index was built is answered where the source has it now (#2343).

use prod_code_testkit::{ScriptedGateway, Workspace, answers};

#[tokio::test]
async fn a_stale_prefix_is_not_the_requested_name() {
    let ws = Workspace::new(&[
        ("src/lib.rs", "pub mod m;\n"),
        ("src/m.rs", "pub fn runner() {}\n"),
    ]);
    let root = ws.root();
    let m = root.join("src/m.rs");
    let path = m.clone();
    // The index still knows the function as `run`, at the position `runner` now starts.
    let gateway = ScriptedGateway::start(move |method, _params| match method {
        "workspace/symbol" => serde_json::json!([answers::symbol("run", 12, &path, 1, 8)]),
        _ => serde_json::Value::Null,
    })
    .await;
    let err = prod_code_mcp::tools::resolve_symbol(gateway.addr(), &root, "m::run", None)
        .await
        .expect_err("`runner` is not `run`");
    assert!(format!("{err:#}").contains("no verified symbol"), "{err:#}");
}

#[tokio::test]
async fn a_column_after_supplementary_characters_stays_in_utf16_units() {
    let line = "const FACE: &str = \"😀😀\"; pub fn record() {}";
    let ws = Workspace::new(&[
        ("src/lib.rs", "pub mod m;\n"),
        ("src/m.rs", &format!("{line}\n")),
    ]);
    let root = ws.root();
    let m = root.join("src/m.rs");
    let at = line.find("record").unwrap();
    let utf16_col = line[..at].encode_utf16().count() as u32 + 1;
    let scalar_col = line[..at].chars().count() as u32 + 1;
    assert_eq!(utf16_col, scalar_col + 2, "two supplementary characters");
    let path = m.clone();
    let gateway = ScriptedGateway::start(move |method, _params| match method {
        "workspace/symbol" => {
            serde_json::json!([answers::symbol("record", 12, &path, 1, utf16_col)])
        }
        _ => serde_json::Value::Null,
    })
    .await;
    let hit = prod_code_mcp::tools::resolve_symbol(gateway.addr(), &root, "m::record", None)
        .await
        .expect("the declaration is verified at its position");
    assert_eq!((hit.path, hit.line, hit.col), (m, 1, utf16_col));
}

#[tokio::test]
async fn a_declaration_moved_since_the_index_was_built_is_answered_at_its_line() {
    let ws = Workspace::new(&[
        ("src/lib.rs", "pub mod m;\n"),
        (
            "src/m.rs",
            "// merged\n// merged\npub const USAGE: &str = \"x\";\npub fn log_failure() {}\n",
        ),
    ]);
    let root = ws.root();
    let m = root.join("src/m.rs");
    let path = m.clone();
    // The index was built before the merge added the two first lines.
    let gateway = ScriptedGateway::start(move |method, params| match method {
        "workspace/symbol" if params["query"] == "USAGE" => {
            serde_json::json!([answers::symbol("USAGE", 14, &path, 1, 11)])
        }
        "workspace/symbol" => {
            serde_json::json!([answers::symbol("log_failure", 12, &path, 2, 8)])
        }
        _ => serde_json::Value::Null,
    })
    .await;
    for (symbol, hint, at) in [
        ("log_failure", Some(m.as_path()), (4, 8)),
        ("log_failure", None, (4, 8)),
        ("m::log_failure", None, (4, 8)),
        ("USAGE", Some(m.as_path()), (3, 11)),
    ] {
        let hit = prod_code_mcp::tools::resolve_symbol(gateway.addr(), &root, symbol, hint)
            .await
            .unwrap_or_else(|e| panic!("{symbol}: {e:#}"));
        assert_eq!((hit.line, hit.col), at, "{symbol} with hint {hint:?}");
    }
}

#[tokio::test]
async fn a_rust_module_path_is_not_a_python_method_of_the_same_name() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        ),
        ("src/lib.rs", "pub mod journal;\n"),
        ("src/journal/mod.rs", "pub mod search;\n"),
        (
            "src/journal/search.rs",
            "pub fn search(query: &str) -> usize {\n    query.len()\n}\n",
        ),
        (
            "plugins/client.py",
            "class Client:\n    def search(self, query):\n        return query\n",
        ),
    ]);
    let root = ws.root();
    // The index lists neither the function nor its module, as in a mixed checkout.
    let gateway = ScriptedGateway::start(|_method, _params| serde_json::json!([])).await;
    let hit = prod_code_mcp::tools::resolve_symbol(gateway.addr(), &root, "search::search", None)
        .await
        .expect("the function of the module");
    assert_eq!(
        (hit.path, hit.line, hit.col),
        (root.join("src/journal/search.rs"), 1, 8)
    );
    let method =
        prod_code_mcp::tools::resolve_symbol(gateway.addr(), &root, "Client::search", None)
            .await
            .expect("a real member of the Python class");
    assert_eq!(
        (method.path, method.line),
        (root.join("plugins/client.py"), 2)
    );
}
