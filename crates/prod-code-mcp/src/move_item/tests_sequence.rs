/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Consecutive moves out of one Rust file, answered by an analyzer that reads the disk.

use super::move_item;
use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use std::{collections::HashMap, path::Path, sync::Mutex};

const MANIFEST: &str = "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const A: &str = "pub struct Counter {\n    pub n: u32,\n}\n\nimpl Counter {\n    pub fn bump(&mut self) {\n        self.n += 1;\n    }\n}\n\npub fn helper() -> u32 {\n    1\n}\n";

fn path_of(params: &serde_json::Value) -> std::path::PathBuf {
    let uri = params
        .pointer("/textDocument/uri")
        .unwrap()
        .as_str()
        .unwrap();
    url::Url::parse(uri).unwrap().to_file_path().unwrap()
}

fn word_at(text: &str, params: &serde_json::Value) -> String {
    let line = params.pointer("/position/line").unwrap().as_u64().unwrap() as usize;
    let col = params
        .pointer("/position/character")
        .unwrap()
        .as_u64()
        .unwrap() as usize;
    let row = text.lines().nth(line).unwrap_or_default();
    let id = |c: char| c.is_alphanumeric() || c == '_';
    let start = row[..col].rfind(|c| !id(c)).map_or(0, |i| i + 1);
    let end = row[col..].find(|c| !id(c)).map_or(row.len(), |i| col + i);
    row[start..end].to_string()
}

/// Outline of `text` as rust-analyzer shapes it: items end at the `}` closing their first line.
fn outline(text: &str) -> serde_json::Value {
    let lines: Vec<&str> = text.lines().collect();
    let close = |from: usize, indent: &str| {
        (from..lines.len())
            .find(|i| lines[*i].starts_with(&format!("{indent}}}")))
            .unwrap_or(from)
    };
    let name_of = |row: &str, kw: &str| {
        let at = row.find(&format!("{kw} "))? + kw.len() + 1;
        let id: String = row[at..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        Some((id, at + 1))
    };
    let mut top = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let row = lines[i];
        let end = close(i, "");
        if let Some((n, col)) = name_of(row, "struct").filter(|_| !row.starts_with(' ')) {
            top.push(answers::document_symbol(
                &n,
                23,
                i as u32 + 1,
                end as u32 + 1,
                col as u32,
            ));
        } else if let Some((n, col)) = name_of(row, "fn").filter(|_| !row.starts_with(' ')) {
            top.push(answers::document_symbol(
                &n,
                12,
                i as u32 + 1,
                end as u32 + 1,
                col as u32,
            ));
        } else if let Some((n, _)) = name_of(row, "impl") {
            let mut kids = Vec::new();
            for j in i + 1..end {
                if let Some((m, col)) = name_of(lines[j], "fn") {
                    let e = close(j, "    ");
                    kids.push(answers::document_symbol(
                        &m,
                        6,
                        j as u32 + 1,
                        e as u32 + 1,
                        col as u32,
                    ));
                }
            }
            top.push(answers::nested(
                answers::document_symbol(&n, 19, i as u32 + 1, end as u32 + 1, 6),
                kids,
            ));
        }
        i = end.max(i) + 1;
    }
    serde_json::Value::Array(top)
}

/// An analyzer over the files under `src`. With `stale`, the outline of a file is the one it
/// had when first asked for: what an analyzer that has not seen a move yet would say.
async fn analyzer(root: std::path::PathBuf, stale: bool, definitions: bool) -> ScriptedGateway {
    let seen: Mutex<HashMap<std::path::PathBuf, serde_json::Value>> = Mutex::default();
    ScriptedGateway::start(move |method, params| {
        let files = |dir: &Path| {
            let mut out = Vec::new();
            fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
                for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        walk(&p, out);
                    } else if p.extension().is_some_and(|x| x == "rs") {
                        out.push(p);
                    }
                }
            }
            walk(dir, &mut out);
            out.sort();
            out
        };
        match method {
            "textDocument/documentSymbol" => {
                let path = path_of(params);
                let fresh = outline(&std::fs::read_to_string(&path).unwrap_or_default());
                if stale {
                    seen.lock().unwrap().entry(path).or_insert(fresh).clone()
                } else {
                    fresh
                }
            }
            "textDocument/references" | "textDocument/definition" => {
                let text = std::fs::read_to_string(path_of(params)).unwrap();
                let word = word_at(&text, params);
                let mut hits = Vec::new();
                let mut def = None;
                for file in files(&root.join("src")) {
                    let body = std::fs::read_to_string(&file).unwrap();
                    for (n, row) in body.lines().enumerate() {
                        let mut from = 0;
                        while let Some(i) = row[from..].find(&word) {
                            let at = from + i;
                            let id = |c: char| c.is_alphanumeric() || c == '_';
                            let ok = !row[..at].chars().next_back().is_some_and(id)
                                && !row[at + word.len()..].chars().next().is_some_and(id);
                            if ok {
                                hits.push((file.clone(), n as u32 + 1, at as u32 + 1));
                                if row.contains(&format!("struct {word}")) {
                                    def = Some((file.clone(), n as u32 + 1, at as u32 + 1));
                                }
                            }
                            from = at + word.len();
                        }
                    }
                }
                if method == "textDocument/definition" {
                    if !definitions {
                        return serde_json::Value::Null;
                    }
                    return def.map_or(serde_json::Value::Null, |(f, l, c)| {
                        answers::locations(&f, &[(l, c)])
                    });
                }
                let mut out = Vec::new();
                for (f, l, c) in hits {
                    out.extend(
                        answers::locations(&f, &[(l, c)])
                            .as_array()
                            .unwrap()
                            .clone(),
                    );
                }
                serde_json::Value::Array(out)
            }
            "textDocument/diagnostic" => answers::no_diagnostics(),
            _ => serde_json::Value::Null,
        }
    })
    .await
}

fn position_of(text: &str, needle: &str) -> (u32, u32) {
    let at = text.find(needle).unwrap();
    let line = text[..at].matches('\n').count() as u32 + 1;
    let col = at - text[..at].rfind('\n').map_or(0, |n| n + 1) + 1;
    (line, col as u32)
}

async fn mv(
    ws: &Workspace,
    remote: &ScriptedGateway,
    from: &str,
    needle: &str,
    name: &str,
    to: &str,
) {
    let text = ws.read(from);
    let (line, col) = position_of(&text, needle);
    let col = col + needle.find(name).unwrap() as u32;
    move_item(
        remote.addr(),
        &ws.root(),
        &ws.path(from),
        line,
        col,
        &ws.path(to),
        true,
        false,
    )
    .await
    .unwrap_or_else(|e| panic!("moving `{name}`: {e:#}"));
}

async fn sequence(stale: bool) {
    let ws = Workspace::new(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "pub mod a;\npub mod b;\n"),
        ("src/a.rs", A),
        ("src/b.rs", "pub fn existing() {}\n"),
    ]);
    let remote = analyzer(ws.root(), stale, true).await;
    mv(
        &ws,
        &remote,
        "src/a.rs",
        "pub struct Counter",
        "Counter",
        "src/b.rs",
    )
    .await;
    mv(
        &ws,
        &remote,
        "src/a.rs",
        "pub fn helper",
        "helper",
        "src/b.rs",
    )
    .await;
    let a = ws.read("src/a.rs");
    assert!(!a.contains("fn helper") && a.contains("fn bump"), "{a}");
    mv(&ws, &remote, "src/a.rs", "pub fn bump", "bump", "src/b.rs").await;
    let (a, b) = (ws.read("src/a.rs"), ws.read("src/b.rs"));
    assert_eq!(a, "\nuse crate::b::Counter;\n\n", "{a}");
    assert_eq!(
        b,
        "pub fn existing() {}\n\npub struct Counter {\n    pub n: u32,\n}\n\npub fn helper() -> u32 {\n    1\n}\n\nimpl crate::b::Counter {\n    pub fn bump(&mut self) {\n        self.n += 1;\n    }\n}\n"
    );
}

#[tokio::test]
async fn a_type_a_function_and_a_method_move_one_after_another_from_one_file() {
    sequence(false).await;
}

#[tokio::test]
async fn consecutive_moves_survive_an_outline_from_before_the_first_move() {
    sequence(true).await;
}

#[tokio::test]
async fn a_method_follows_its_type_after_the_type_moved_even_when_the_analyzer_cannot_resolve_it() {
    let ws = Workspace::new(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "pub mod a;\npub mod b;\n"),
        ("src/a.rs", A),
        ("src/b.rs", "pub fn existing() {}\n"),
    ]);
    let remote = analyzer(ws.root(), false, false).await;
    // Before the type moves nothing can resolve it either, so the type moves first on its own
    // analyzer answers; here only the method move runs blind.
    let with_definitions = analyzer(ws.root(), false, true).await;
    mv(
        &ws,
        &with_definitions,
        "src/a.rs",
        "pub struct Counter",
        "Counter",
        "src/b.rs",
    )
    .await;
    mv(&ws, &remote, "src/a.rs", "pub fn bump", "bump", "src/b.rs").await;
    let b = ws.read("src/b.rs");
    assert!(
        b.contains("impl crate::b::Counter {\n    pub fn bump(&mut self) {"),
        "{b}"
    );
    assert!(!ws.read("src/a.rs").contains("fn bump"));
}

#[tokio::test]
async fn a_use_super_reexport_of_the_moved_name_is_not_imported_again() {
    let ws = Workspace::new(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "pub mod a;\npub mod b;\n"),
        ("src/a.rs", "pub struct Shape;\n"),
        ("src/b.rs", "pub use crate::a::Shape;\n\npub mod user;\n"),
        (
            "src/b/user.rs",
            "use super::Shape;\n\npub fn make() -> Shape {\n    Shape\n}\n",
        ),
    ]);
    let remote = analyzer(ws.root(), false, true).await;
    mv(
        &ws,
        &remote,
        "src/a.rs",
        "pub struct Shape",
        "Shape",
        "src/b.rs",
    )
    .await;
    let user = ws.read("src/b/user.rs");
    assert_eq!(user.matches("use ").count(), 1, "{user}");
    assert!(user.starts_with("use super::Shape;"), "{user}");
    let b = ws.read("src/b.rs");
    assert_eq!(b.matches("Shape;").count(), 1, "{b}");
    assert!(!b.contains("use crate::a::Shape"), "{b}");
}
