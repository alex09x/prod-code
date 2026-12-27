/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::move_item::programs::programs;
use crate::signature::programs::renamed;
use crate::signature::references::references;
use prod_code_testkit::{ScriptedGateway, Workspace};

const SHARED: &str = "tests/common/mod.rs";
const CLOSED: &str = "#![cfg(feature = \"net\")]\n";

fn project() -> Workspace {
    let program = "mod common;\n\n#[test]\nfn t() {\n    common::setup();\n}\n";
    Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"shop\"\nedition = \"2024\"\n",
        ),
        (
            "src/lib.rs",
            "pub fn price() {}\n\npub fn twice() {\n    price();\n}\n",
        ),
        ("src/other.rs", "fn other() {\n    price();\n}\n"),
        (SHARED, "/// `setup` is for all.\npub fn setup() {}\n"),
        ("tests/a.rs", program),
        ("tests/b.rs", program),
        ("tests/c.rs", program),
        ("tests/net.rs", &format!("{CLOSED}{program}")),
        (
            "tests/d.rs",
            "fn setup() {}\n\n#[test]\nfn t() {\n    // setup\n    setup();\n}\n",
        ),
    ])
}

fn at(file: &Path, line: u32, col: u32) -> Value {
    json!({
        "uri": url::Url::from_file_path(file).unwrap().to_string(),
        "range": {
            "start": { "line": line, "character": col },
            "end": { "line": line, "character": col + 5 },
        },
    })
}

/// An analyzer that knows the shared file and one of the programs, and what it was asked.
async fn analyzer(root: PathBuf) -> (ScriptedGateway, Arc<Mutex<Vec<String>>>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&asked);
    let gateway = ScriptedGateway::start(move |method, params| {
        let Some(uri) = params["textDocument"]["uri"].as_str() else {
            return Value::Null;
        };
        let file = url::Url::parse(uri).unwrap().to_file_path().unwrap();
        let short = file
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        log.lock().unwrap().push(format!("{method} {short}"));
        if short == "tests/net.rs" {
            return Value::Null;
        }
        let program = if short == SHARED {
            "tests/a.rs"
        } else {
            &short
        };
        let program = root.join(program);
        let (declared, used) = match short.as_str() {
            "src/lib.rs" => (at(&file, 0, 7), at(&file, 3, 4)),
            "tests/d.rs" => (at(&file, 0, 3), at(&file, 5, 4)),
            _ => (at(&root.join(SHARED), 1, 7), at(&program, 4, 12)),
        };
        let change = |it: &Value| {
            let name = params["newName"].clone();
            json!([{ "range": it["range"], "newText": name }])
        };
        match method {
            "textDocument/definition" => declared,
            "textDocument/references" => json!([used]),
            _ => {
                let mut changes = serde_json::Map::new();
                for it in [&declared, &used] {
                    changes.insert(it["uri"].as_str().unwrap().to_string(), change(it));
                }
                json!({ "changes": changes })
            }
        }
    });
    (gateway.await, asked)
}

/// Four programs compile the file, and the analyzer knows nothing about the one for a feature. The
/// one that has a function of its own by the name is asked and left alone.
#[tokio::test]
async fn a_shared_file_has_the_uses_of_all_programs() {
    let ws = project();
    let root = ws.root();
    let (gateway, _) = analyzer(root.clone()).await;
    let mut found = references(gateway.addr(), &root, &root.join(SHARED), 2, 8)
        .await
        .unwrap();
    found.sort();
    let wanted = [("a", 5), ("b", 5), ("c", 5), ("net", 6)];
    let wanted = wanted.map(|(it, line)| (root.join(format!("tests/{it}.rs")), line, 13));
    assert_eq!(found, wanted);
}

/// `src/cli.rs` is a module of the program, and the build script includes its text.
#[tokio::test]
async fn an_included_file_is_of_both_programs() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"shop\"\nedition = \"2024\"\n",
        ),
        (
            "src/main.rs",
            "mod cli;\n\nfn main() {\n    cli::setup();\n}\n",
        ),
        ("src/cli.rs", "pub fn setup() {}\n"),
        (
            "build.rs",
            "include!(\"src/cli.rs\");\n\nfn main() {\n    setup();\n}\n",
        ),
    ]);
    let root = ws.root();
    let files = ["src/cli.rs", "src/main.rs", "build.rs"].map(|it| root.join(it));
    let [cli, main, build] = files.clone();
    let gateway = ScriptedGateway::start(move |method, params| {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
        match (method, uri.ends_with("src/cli.rs")) {
            ("textDocument/definition", true) => at(&files[0], 0, 7),
            ("textDocument/references", true) => json!([at(&files[2], 3, 4)]),
            _ => Value::Null,
        }
    });
    let gateway = gateway.await;
    let mut found = references(gateway.addr(), &root, &cli, 1, 8).await.unwrap();
    found.sort();
    assert_eq!(found, [(build, 4, 5), (main, 4, 10)]);
}

#[tokio::test]
async fn a_rename_reaches_all_programs() {
    let ws = project();
    let root = ws.root();
    let (gateway, _) = analyzer(root.clone()).await;
    let place = (root.join(SHARED), 2, 8);
    let uri = |it: &str| {
        at(&root.join(it), 1, 7)["uri"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let edit = json!({ "changes": {
        uri(SHARED): [{ "range": at(&place.0, 1, 7)["range"], "newText": "prepare" }],
        uri("tests/a.rs"): [{ "range": at(&place.0, 4, 12)["range"], "newText": "prepare" }],
    }});
    let edit = renamed(gateway.addr(), &root, &place, "prepare", edit).await;
    let changes = edit["changes"].as_object().unwrap();
    for file in [
        SHARED,
        "tests/a.rs",
        "tests/b.rs",
        "tests/c.rs",
        "tests/net.rs",
    ] {
        assert_eq!(changes[&uri(file)].as_array().unwrap().len(), 1, "{file}");
    }
    assert_eq!(changes.len(), 5, "{edit:#}");
    let net = json!([{ "range": at(&place.0, 5, 12)["range"], "newText": "prepare" }]);
    assert_eq!(changes[&uri("tests/net.rs")], net);
}

/// `src/` has one program here. Nothing is looked for.
#[tokio::test]
async fn a_file_of_one_program_costs_one_question() {
    let ws = project();
    let root = ws.root();
    let (gateway, asked) = analyzer(root.clone()).await;
    let found = references(gateway.addr(), &root, &root.join("src/lib.rs"), 1, 8).await;
    assert_eq!(found.unwrap().len(), 1);
    let asked = asked.lock().unwrap();
    let questions = asked.iter().filter(|it| !it.contains("/didOpen"));
    assert_eq!(questions.count(), 2, "{asked:?}");
}

/// The places in all programs of a file that the sources are sure of.
fn sure(ws: &Workspace, (file, line, column): (&str, u32, u32), name: &str) -> Vec<String> {
    let root = ws.root();
    let programs = programs(&root, &(root.join(file), line, column), name);
    let places = programs.all.into_iter().flat_map(|it| it.places);
    let sure = places.filter(|it| it.is_sure).map(|it| {
        let (file, line, column) = it.at;
        let file = file.strip_prefix(&root).unwrap().display().to_string();
        format!("{}:{line}:{column}", file.replace('\\', "/"))
    });
    let mut sure: Vec<String> = sure.collect();
    sure.sort();
    sure
}

/// A variant was looked for as an item of its module, and one test program alone had the new name.
#[test]
fn a_variant_is_one_of_its_enum() {
    let program = "mod common;\nuse common::Kind::{self, Red};\n\n#[test]\nfn t() {\n    \
                   let all = (Kind::Red, common::Kind::Tup(3));\n    matches!(all.0, Red);\n}\n";
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"shop\"\nedition = \"2024\"\n",
        ),
        ("src/lib.rs", ""),
        (SHARED, "pub enum Kind {\n    Red,\n    Tup(u8),\n}\n"),
        ("tests/a.rs", program),
        ("tests/b.rs", program),
    ]);
    let red = ["2:26", "6:22", "7:21"].map(String::from);
    let of = |all: &[String]| -> Vec<String> {
        let files = ["a", "b"].iter();
        let all = files.flat_map(|file| all.iter().map(move |it| format!("tests/{file}.rs:{it}")));
        all.collect()
    };
    assert_eq!(sure(&ws, (SHARED, 2, 5), "Red"), of(&red));
    let tup = ["6:41".to_string()];
    assert_eq!(sure(&ws, (SHARED, 3, 5), "Tup"), of(&tup));
}

/// The build script has no module with what it includes. From a use in the program the name was not
/// found there.
#[test]
fn the_including_file_has_the_names_of_the_included_one() {
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"shop\"\nedition = \"2024\"\n",
        ),
        (
            "src/main.rs",
            "mod cli;\n\nfn main() {\n    cli::command(1);\n}\n",
        ),
        ("src/cli.rs", "pub fn command(n: u8) {}\n"),
        (
            "build.rs",
            "include!(\"src/cli.rs\");\n\nfn main() {\n    command(1);\n    other::command(1);\n}\n",
        ),
    ]);
    let found = sure(&ws, ("src/cli.rs", 1, 8), "command");
    assert_eq!(found, ["build.rs:4:5", "src/main.rs:4:10"]);
}
