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
use serde_json::json;

#[tokio::test]
async fn rust_module_is_not_treated_as_a_type_owning_methods() {
    use prod_code_testkit::{ScriptedGateway, Workspace, answers};
    let ws = Workspace::new(&[("sample.rs", "pub mod Store {}\n")]);
    let path = ws.path("sample.rs");
    let gw = ScriptedGateway::start(move |method, _| {
        if method == "workspace/symbol" {
            json!([answers::symbol("Store", 2, &path, 1, 9)])
        } else {
            json!(null)
        }
    })
    .await;
    let result = type_members(gw.addr(), &ws.root(), &["Store"], "value", None)
        .await
        .unwrap();
    assert_eq!(result.len(), 0);
    assert_eq!(gw.calls(), 1);
}

/// A search for `Exec` lists the variant `Command::Exec` too since Rust Intelligence 0.6.0.
#[tokio::test]
async fn a_variant_owns_its_fields_only_when_its_enum_is_named_or_no_type_has_the_name() {
    use prod_code_testkit::{ScriptedGateway, Workspace, answers};
    let ws = Workspace::new(&[
        (
            "exec.rs",
            "pub struct Exec;\nimpl Exec { pub fn cancel(&self) {} }\n",
        ),
        ("command.rs", "pub enum Command { Exec { cancel: bool } }\n"),
        ("run.rs", "pub fn exec() { let cancel = 1; }\n"),
    ]);
    let (exec, command, run) = (ws.path("exec.rs"), ws.path("command.rs"), ws.path("run.rs"));
    let has_type = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let typed = has_type.clone();
    let gw = ScriptedGateway::start(move |method, params| {
        if method == "workspace/symbol" {
            let mut variant = answers::symbol("Exec", 22, &command, 1, 20);
            variant["containerPath"] = "app::Command".into();
            let mut found = vec![variant, answers::symbol("exec", 12, &run, 1, 8)];
            if typed.load(std::sync::atomic::Ordering::SeqCst) {
                found.push(answers::symbol("Exec", 23, &exec, 1, 12));
            }
            return json!(found);
        }
        let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
        assert!(!uri.ends_with("/run.rs"), "a function owns no members");
        let owned = |owner: &str, kind: u32, of: u32| {
            let member = answers::document_symbol("cancel", of, 1, 1, 27);
            json!([answers::nested(
                answers::document_symbol(owner, kind, 1, 1, 12),
                vec![member]
            )])
        };
        match uri.rsplit('/').next() {
            Some("exec.rs") => owned("Exec", 23, 6),
            Some("command.rs") => {
                let variant = owned("Exec", 22, 8)[0].take();
                json!([answers::nested(
                    answers::document_symbol("Command", 10, 1, 1, 10),
                    vec![variant]
                )])
            }
            _ => json!([]),
        }
    })
    .await;
    let files = async |owner: &[&str]| {
        let members = type_members(gw.addr(), &ws.root(), owner, "cancel", None).await;
        let name = |hit: &SymbolHit| hit.path.file_name().unwrap().to_string_lossy().into_owned();
        members.unwrap().iter().map(name).collect::<Vec<_>>()
    };
    assert_eq!(files(&["Exec"]).await, ["exec.rs"]);
    assert_eq!(files(&["Command", "Exec"]).await, ["command.rs"]);
    has_type.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(files(&["Exec"]).await, ["command.rs"]);
}

/// ridx has no kind for a `union`, and lists it as LSP kind 13, a variable.
#[tokio::test]
async fn a_union_owns_its_fields() {
    use prod_code_testkit::{ScriptedGateway, Workspace, answers};
    let ws = Workspace::new(&[("bits.rs", "pub union Bits { raw: u32 }\n")]);
    let bits = ws.path("bits.rs");
    let gw = ScriptedGateway::start(move |method, _| {
        if method == "workspace/symbol" {
            return json!([answers::symbol("Bits", 13, &bits, 1, 11)]);
        }
        let raw = answers::document_symbol("raw", 8, 1, 1, 18);
        json!([answers::nested(
            answers::document_symbol("Bits", 23, 1, 1, 11),
            vec![raw]
        )])
    })
    .await;
    let members = type_members(gw.addr(), &ws.root(), &["Bits"], "raw", None)
        .await
        .unwrap();
    assert_eq!((members.len(), members[0].col), (1, 18));
}

#[tokio::test]
async fn absent_owner_has_no_members_without_asking_an_analyzer() {
    let ws = prod_code_testkit::Workspace::new(&[]);
    let members = type_members(
        "127.0.0.1:1".parse().unwrap(),
        &ws.root(),
        &[],
        "value",
        None,
    )
    .await
    .unwrap();
    assert_eq!(members.len(), 0);
}

#[test]
fn member_coordinates_prefer_selection_then_range_then_location() {
    for (symbol, expected) in [
        (
            json!({"name":"雪","kind":6,"selectionRange":{"start":{"line":2,"character":3}},"range":{"start":{"line":0,"character":0}}}),
            ("雪", 6, 3, 4),
        ),
        (
            json!({"name":"value","range":{"start":{"line":0,"character":0}}}),
            ("value", 0, 1, 1),
        ),
        (
            json!({"name":"value","kind":8,"location":{"range":{"start":{"line":4,"character":7}}}}),
            ("value", 8, 5, 8),
        ),
    ] {
        assert_eq!(
            member_at(&symbol).unwrap(),
            (expected.0.into(), expected.1, expected.2, expected.3)
        );
    }
    for (symbol, expected) in [
        (
            json!({"name":"value"}),
            "malformed LSP member symbol: missing selection range start",
        ),
        (
            json!({"range":{"start":{"line":0,"character":0}}}),
            "malformed LSP member symbol: missing name",
        ),
        (
            json!({"name":"value","range":{"start":{"line":-1,"character":0}}}),
            "malformed LSP member symbol `value`: `line` must be a non-negative integer",
        ),
    ] {
        assert_eq!(member_at(&symbol).unwrap_err().to_string(), expected);
    }
}

#[test]
fn member_collection_distinguishes_rust_locals_from_python_attributes() {
    let root = Path::new("/ws");
    let symbols = json!([{
        "name":"Store", "kind":23, "children":[
            {"name":"value","kind":13,"range":{"start":{"line":1,"character":4}}},
            {"name":"value","kind":8,"range":{"start":{"line":2,"character":4}}}
        ]
    }]);
    for (path, expected) in [
        ("/ws/sample.rs", vec![("value".into(), 8, 3, 5)]),
        (
            "/ws/sample.py",
            vec![("value".into(), 13, 2, 5), ("value".into(), 8, 3, 5)],
        ),
    ] {
        let mut hits = Vec::new();
        collect_members(
            &symbols,
            root,
            Path::new(path),
            &["Store"],
            "value",
            &[],
            &mut hits,
        )
        .unwrap();
        assert_eq!(hits, expected);
    }
    let mut hits = Vec::new();
    collect_members(
        &json!([{"name":"Store","kind":12,"children":[{"name":"value","kind":13}]}]),
        root,
        Path::new("/ws/sample.py"),
        &["Store"],
        "value",
        &[],
        &mut hits,
    )
    .unwrap();
    assert_eq!(hits, vec![]);
    collect_members(
        &json!(null),
        root,
        Path::new("/ws/sample.rs"),
        &[],
        "value",
        &[],
        &mut hits,
    )
    .unwrap();
    assert_eq!(hits, vec![]);
}
