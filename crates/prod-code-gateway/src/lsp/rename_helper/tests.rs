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
use std::fs;

#[test]
fn language_ids_and_project_configs_are_exact_and_case_sensitive() {
    for (extensions, expected) in [
        ("rs", "rust"),
        ("go", "go"),
        ("py pyi", "python"),
        ("ts mts cts", "typescript"),
        ("tsx", "typescriptreact"),
        ("js mjs cjs", "javascript"),
        ("jsx", "javascriptreact"),
        ("astro", "astro"),
        ("svelte", "svelte"),
        ("vue", "vue"),
        ("html htm", "html"),
        ("css scss sass less", "css"),
        ("xml svg", "xml"),
        ("c h", "c"),
        ("cpp cc cxx hpp hh hxx ixx", "cpp"),
        ("m", "objective-c"),
        ("mm", "objective-cpp"),
        ("swift", "swift"),
        ("cs", "csharp"),
        ("java", "java"),
        ("kt kts", "kotlin"),
        ("scala sc", "scala"),
        ("php phtml", "php"),
        ("rb erb rake gemspec", "ruby"),
        ("zig zon", "zig"),
        ("dart", "dart"),
        ("lua", "lua"),
        ("hs lhs", "haskell"),
        ("ml mli", "ocaml"),
        ("ex exs", "elixir"),
        ("clj cljs cljc edn", "clojure"),
        ("jl", "julia"),
        ("r R Rmd", "r"),
        ("erl hrl", "erlang"),
        ("pl pm", "perl"),
        ("sol", "solidity"),
        ("nim nims nimble", "nim"),
        ("d di", "d"),
        ("f for f90 f95 f03 f08", "fortran"),
        ("cr", "crystal"),
        ("groovy gvy gy gsh gradle", "groovy"),
        ("adb ads", "ada"),
        ("v vh", "v"),
        ("rkt", "racket"),
        ("tf tfvars", "terraform"),
        ("nix", "nix"),
        ("s S asm", "assembly"),
        ("sql", "sql"),
        ("graphql gql", "graphql"),
        ("proto", "proto"),
        ("thrift", "thrift"),
        ("toml", "toml"),
        ("json", "json"),
        ("yaml yml", "yaml"),
        ("md markdown", "markdown"),
        ("sh bash zsh", "shellscript"),
        ("cmake", "cmake"),
        ("unknown RS", "plaintext"),
    ] {
        for ext in extensions.split_whitespace() {
            assert_eq!(
                language_id_for_server_path(Path::new(&format!("nested/file.{ext}"))),
                expected,
                "{ext}"
            );
        }
    }
    for (name, expected) in [
        ("CMakeLists.txt", "cmake"),
        ("Dockerfile", "dockerfile"),
        ("Containerfile", "dockerfile"),
        ("Makefile", "makefile"),
        ("makefile", "makefile"),
        ("GNUmakefile", "makefile"),
        ("", "plaintext"),
    ] {
        assert_eq!(language_id_for_server_path(Path::new(name)), expected);
    }
    for name in [
        "tsconfig.json",
        "jsconfig.json",
        "package.json",
        "deno.json",
        "pyproject.toml",
        "setup.cfg",
        "setup.py",
        "pyrightconfig.json",
        "uv.lock",
        "CMakeLists.txt",
        "compile_commands.json",
        ".clangd",
        "meson.build",
        "Package.swift",
        "Package.resolved",
        "project.pbxproj",
        "go.mod",
        "go.work",
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        "prod-code.toml",
        "requirements-dev.txt",
    ] {
        assert!(is_project_config_file(&format!("nested/{name}")), "{name}");
    }
    for name in [
        "",
        "file.rs",
        "Cargo.toml.bak",
        "PACKAGE.JSON",
        "requirements/subdir",
    ] {
        assert!(!is_project_config_file(name), "{name}");
    }
}

#[tokio::test]
async fn rename_opens_unique_readable_references_and_closes_them_even_on_refusal() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("reference.py");
    fs::write(&path, "name = 'é😀'\r\n").unwrap();
    let own = file_uri(&temp.path().join("own.py"));
    let reference = file_uri(&path);
    let oversized = temp.path().join("oversized.py");
    fs::write(&oversized, vec![b' '; 2 * 1024 * 1024 + 1]).unwrap();
    let invalid = temp.path().join("invalid.py");
    fs::write(&invalid, [0xff]).unwrap();
    let engine = crate::lsp::test_support::server(temp.path(), json!({
        "textDocument/references":{"result":[{"uri":own},{"uri":reference},{"uri":reference},{"uri":file_uri(&oversized)},{"uri":file_uri(&invalid)},{"uri":file_uri(&temp.path().join("missing.py"))},{"uri":42},{}]},
        "textDocument/rename":{"error":{"code":-32602,"message":"rename refused"}}
    })).await;
    let (response, count) = rename_with_references_open(
        &engine,
        json!({"textDocument":{"uri":own},"position":{"line":0,"character":0},"newName":"renamed"}),
    )
    .await;
    assert_eq!(count, 1);
    assert_eq!(response.unwrap()["error"]["message"], "rename refused");
    let events = engine.send_request("test/events", json!({})).await.unwrap();
    let relevant: Vec<_> = events["result"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| {
            matches!(
                v["method"].as_str(),
                Some("textDocument/didOpen" | "textDocument/didClose")
            )
        })
        .cloned()
        .collect();
    assert_eq!(
        relevant,
        vec![
            json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":reference,"languageId":"python","version":1,"text":"name = 'é😀'\r\n"}}}),
            json!({"method":"textDocument/didClose","params":{"textDocument":{"uri":reference}}})
        ]
    );
}

/// ridx reads closed files itself since 0.6.0. An older one has to have a changed file open.
#[cfg(unix)]
#[tokio::test]
async fn a_server_that_reads_the_files_has_none_opened_for_it() {
    for (outdated, opened) in [(json!({"outdatedFiles": []}), 0), (json!({}), 1)] {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("used.rs");
        fs::write(&path, "crate::old();\n").unwrap();
        let mut root = json!({"root": temp.path(), "indexed": true, "building": false,
            "pendingChanges": false, "changedFiles": [], "changedFileCount": 0});
        root.as_object_mut()
            .unwrap()
            .extend(outdated.as_object().unwrap().clone());
        let capabilities = json!({"experimental": {"ridx": {
            "requestOptions": {"minVersion": 1}, "methods": {"ridx/status": 2}}}});
        let answers = json!({
            "initialize": {"result": {"capabilities": capabilities}},
            "ridx/status": {"result": {"roots": [root]}},
            "textDocument/references": {"result": [{"uri": file_uri(&path)}]},
            "textDocument/rename": {"result": {"changes": {}}},
        });
        let engine = crate::lsp::test_support::ridx_server_answering(
            temp.path(),
            answers,
            Default::default(),
        )
        .await;
        engine.initialize().await.unwrap();
        let own = file_uri(&temp.path().join("own.rs"));
        let params =
            json!({"textDocument":{"uri":own},"position":{"line":0,"character":0},"newName":"new"});
        let (response, count) = rename_with_references_open(&engine, params).await;
        assert_eq!(response.unwrap()["result"], json!({"changes": {}}));
        assert_eq!(count, opened, "{outdated}");
    }
}

#[tokio::test]
async fn malformed_reference_results_still_forward_rename() {
    for refs in [
        json!({"result":null}),
        json!({"error":{"code":-1,"message":"no references"}}),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let edit = json!({"changes":{}});
        let engine = crate::lsp::test_support::server(
            temp.path(),
            json!({"textDocument/references":refs,"textDocument/rename":{"result":edit}}),
        )
        .await;
        let (response, count) = rename_with_references_open(&engine, json!({})).await;
        assert_eq!(count, 0);
        assert_eq!(response.unwrap()["result"], edit);
    }
}

#[test]
fn the_rename_budget_is_below_the_mcp_call_limit() {
    assert!(RENAME_BUDGET < prod_code_mcp::MCP_TOOL_CALL_TIMEOUT);
}

#[tokio::test]
async fn a_rename_the_server_does_not_answer_is_refused_naming_the_step_and_closes_documents() {
    let temp = tempfile::tempdir().unwrap();
    let mut refs = vec![];
    for n in 0..3 {
        let p = temp.path().join(format!("r{n}.rs"));
        fs::write(&p, "fn f() {}\n").unwrap();
        refs.push(json!({"uri": file_uri(&p)}));
    }
    let own = file_uri(&temp.path().join("own.rs"));
    let engine = crate::lsp::test_support::server(
        temp.path(),
        json!({"textDocument/references":{"result":refs},"textDocument/rename":{"hang":true}}),
    )
    .await;
    let (response, count) = rename_within(
        &engine,
        json!({"textDocument":{"uri":own},"position":{"line":0,"character":0},"newName":"x"}),
        std::time::Duration::from_millis(700),
    )
    .await;
    assert_eq!(count, 3);
    let err = format!("{:#}", response.unwrap_err());
    assert!(err.contains("the server's rename request"), "{err}");
    assert!(err.contains("no file was changed"), "{err}");
    let events = engine.send_request("test/events", json!({})).await.unwrap();
    let methods: Vec<&str> = events["result"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v["method"].as_str())
        .collect();
    let opens = methods
        .iter()
        .filter(|m| **m == "textDocument/didOpen")
        .count();
    let closes = methods
        .iter()
        .filter(|m| **m == "textDocument/didClose")
        .count();
    assert_eq!((opens, closes), (3, 3));
}

#[cfg(unix)]
#[tokio::test]
async fn a_rename_whose_index_gate_does_not_finish_is_refused_with_no_edit() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_string_lossy().into_owned();
    let answers = json!({
        "initialize": {"result": {"capabilities": {"experimental": {"ridx": {
            "requestOptions": {"minVersion": 1},
            "methods": {"ridx/status": 2}}}}}},
        "ridx/status": {"result": {"roots": [{"root": root, "indexed": true, "building": true}]}},
        "textDocument/rename": {"result": {"changes": {"file:///a.rs": []}}},
    });
    let settings = prod_code_engine_generic::GenericLspConfig {
        index_wait: std::time::Duration::from_secs(20),
        ..Default::default()
    };
    let engine =
        crate::lsp::test_support::ridx_server_answering(temp.path(), answers, settings).await;
    engine.initialize().await.unwrap();
    let started = std::time::Instant::now();
    let (response, count) = rename_within(
        &engine,
        json!({"textDocument":{"uri":"file:///a.rs"},"position":{"line":0,"character":0},"newName":"x"}),
        std::time::Duration::from_millis(600),
    )
    .await;
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    assert_eq!(count, 0);
    let err = format!("{:#}", response.unwrap_err());
    assert!(err.contains("the index wait"), "{err}");
    let events = engine.send_request("test/events", json!({})).await.unwrap();
    assert!(
        events["result"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["method"] != "textDocument/didOpen")
    );
}

/// A pub field renamed with references in test modules and a second crate is answered with
/// one edit covering every file, or refused; here the server answers with the edit.
#[tokio::test]
async fn a_field_rename_with_references_in_test_modules_and_a_second_crate_is_applied() {
    let temp = tempfile::tempdir().unwrap();
    let mut refs = vec![];
    let mut changes = serde_json::Map::new();
    for (krate, n) in [("a", 6), ("b", 6)] {
        for i in 0..n {
            let p = temp.path().join(format!("{krate}/src/m{i}/tests.rs"));
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, "let S { field, .. } = s; assert_eq!(s.field, 1);\n").unwrap();
            let uri = file_uri(&p);
            refs.push(json!({"uri": uri}));
            refs.push(json!({"uri": uri}));
            changes.insert(uri, json!([{"newText":"renamed"}]));
        }
    }
    let own = file_uri(&temp.path().join("a/src/lib.rs"));
    let engine = crate::lsp::test_support::server(
        temp.path(),
        json!({"textDocument/references":{"result":refs},"textDocument/rename":{"result":{"changes":changes}}}),
    )
    .await;
    let (response, count) = rename_within(
        &engine,
        json!({"textDocument":{"uri":own},"position":{"line":0,"character":0},"newName":"renamed"}),
        std::time::Duration::from_secs(20),
    )
    .await;
    assert_eq!(count, 12);
    assert_eq!(
        response.unwrap()["result"]["changes"]
            .as_object()
            .unwrap()
            .len(),
        12
    );
}
