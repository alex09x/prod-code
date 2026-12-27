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
use crate::move_polyglot::js::settings::plain_json;
use prod_code_testkit::Workspace;
use serde_json::Value;

fn checkout() -> Workspace {
    Workspace::new(&[
        (
            "tsconfig.json",
            "{\n  // the one for all\n  \"extends\": \"./base\",\n}\n",
        ),
        (
            "base.json",
            "{ \"compilerOptions\": { \"paths\": { \"@/*\": [\"./src/*\"], /* one */ \"shop\": [\"./src/index.ts\",], }, } }\n",
        ),
        (
            "app/jsconfig.json",
            "{ \"compilerOptions\": { \"baseUrl\": \"src\" } }\n",
        ),
        ("app/src/lib/a.js", ""),
        ("src/index.ts", ""),
        ("src/lib/a.ts", ""),
        ("src/lib/b.ts", ""),
        ("src/lib/forms/index.ts", ""),
        ("src/lib/a.cjs", ""),
        ("src/view.tsx", ""),
        ("src/App.vue", ""),
        ("node_modules/x/index.js", ""),
        (".storybook/preview.js", ""),
    ])
}

fn files(ws: &Workspace) -> Files {
    Files::new(&ws.root(), &sources(&ws.root()))
}

#[test]
fn an_import_leads_to_the_file_that_the_compiler_finds() {
    let ws = checkout();
    let files = files(&ws);
    let found = |from: &str, module: &str| {
        let found = files.find(&ws.path(from), module);
        found.map_or("-".to_string(), |it| {
            it.strip_prefix(ws.root())
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
    };
    for (from, module, file) in [
        ("src/index.ts", "./lib/a", "src/lib/a.ts"),
        ("src/index.ts", "./lib/a.js", "src/lib/a.ts"),
        ("src/index.ts", "./lib/a.cjs", "src/lib/a.cjs"),
        ("src/index.ts", "./lib/forms", "src/lib/forms/index.ts"),
        ("src/index.ts", "./view.jsx", "src/view.tsx"),
        ("src/lib/forms/index.ts", "..", "-"),
        ("src/lib/a.ts", "..", "src/index.ts"),
        ("src/lib/a.ts", "@/lib/b", "src/lib/b.ts"),
        ("src/lib/a.ts", "shop", "src/index.ts"),
        ("src/lib/a.ts", "shop/a", "-"),
        ("src/lib/a.ts", "x", "-"),
        ("app/src/lib/a.js", "lib/a", "app/src/lib/a.js"),
        ("src/index.ts", "./style.css", "-"),
    ] {
        assert_eq!(found(from, module), file, "{module} in {from}");
    }
    let all: Vec<_> = files
        .scripts
        .iter()
        .map(|it| it.file_name().unwrap())
        .collect();
    assert!(all.contains(&std::ffi::OsStr::new("preview.js")), "{all:?}");
    assert!(all.contains(&std::ffi::OsStr::new("App.vue")), "{all:?}");
    assert_eq!(files.scripts.len(), 9, "{all:?}");
    let a = ws.path("src/lib/a.ts");
    assert!(files.can_be(&ws.path("src/index.ts"), "~/lib/a.js", &a));
    assert!(!files.can_be(&ws.path("src/index.ts"), "@/lib/a.js", &a));
    assert!(!files.can_be(&ws.path("src/index.ts"), "react", &a));
}

#[test]
fn an_import_names_a_file_in_the_way_of_another_one() {
    let ws = checkout();
    let files = files(&ws);
    let (a, b) = (ws.path("src/lib/a.ts"), ws.path("src/lib/b.ts"));
    let name = |to: &Path, like: &str| files.name(&ws.path("src/index.ts"), to, like, &a);
    for (like, named) in [
        ("./lib/a", "./lib/b"),
        ("./lib/a.js", "./lib/b.js"),
        ("./lib/a.ts", "./lib/b.ts"),
        ("@/lib/a", "@/lib/b"),
        ("@/lib/a.js", "@/lib/b.js"),
    ] {
        assert_eq!(name(&b, like), named, "{like}");
    }
    assert_eq!(
        name(&ws.path("src/lib/forms/index.ts"), "./lib/a"),
        "./lib/forms"
    );
    assert_eq!(
        name(&ws.path("src/lib/forms/index.ts"), "./lib/a.js"),
        "./lib/forms/index.js"
    );
    assert_eq!(name(&ws.path("src/view.tsx"), "./lib/a.js"), "./view.js");
    assert_eq!(name(&ws.path("src/x.mjs"), "./lib/a"), "./x.mjs");
    assert_eq!(name(&ws.path("src/x.jsx"), "./lib/a.js"), "./x.jsx");
    // The alias has no name for a file outside of its folder.
    assert_eq!(name(&ws.path("tools/x.ts"), "@/lib/a"), "../tools/x");
}

#[test]
fn a_package_leads_to_what_it_is_built_from() {
    let ws = Workspace::new(&[
        (
            "a/package.json",
            "{ \"name\": \"a\", \"main\": \"./dist/esm/main.js\" }",
        ),
        ("a/src/main.ts", ""),
        ("a/src/deep/x.ts", ""),
        (
            "b/package.json",
            "{ \"name\": \"@x/b\", \"exports\": { \".\": { \"types\": \"./dist/b.d.ts\", \"import\": \"./dist/b.mjs\" }, \"./*\": \"./src/of/*.ts\" } }",
        ),
        ("b/src/b.ts", ""),
        ("b/src/of/x.ts", ""),
        (
            "c/package.json",
            "{ \"name\": \"c\", \"exports\": \"./index.js\" }",
        ),
        ("c/index.js", ""),
        (
            "d/package.json",
            "{ \"name\": \"d\", \"main\": \"gone.js\" }",
        ),
        ("e/x/package.json", "{ \"name\": \"c\" }"),
        ("e/x/index.js", ""),
        ("e/use.ts", ""),
        ("use.ts", ""),
    ]);
    let files = files(&ws);
    let from = ws.path("use.ts");
    for (module, file) in [
        ("a", Some("a/src/main.ts")),
        ("a/src/main", Some("a/src/main.ts")),
        ("a/deep/x", Some("a/src/deep/x.ts")),
        ("@x/b", Some("b/src/b.ts")),
        ("@x/b/x", Some("b/src/of/x.ts")),
        ("c", Some("c/index.js")),
        ("d", None),
        ("x", None),
    ] {
        assert_eq!(
            files.find(&from, module),
            file.map(|it| ws.path(it)),
            "{module}"
        );
        assert_eq!(files.find_itself(&from, module), None, "{module}");
    }
    // The nearest one of the name.
    let near = files.find(&ws.path("e/use.ts"), "c");
    assert_eq!(near, Some(ws.path("e/x/index.js")));
    // It is in the checkout, and nothing tells what it shows.
    assert!(files.can_be(&from, "d", &ws.path("d/lib.js")));
    assert!(!files.can_be(&from, "d", &ws.path("c/index.js")));
    assert_eq!(files.packages.around(&ws.path("b/src/b.ts")), Some("@x/b"));
    assert_eq!(files.packages.around(&from), None);
}

#[test]
fn settings_may_have_comments_and_more_commas() {
    let text = "{ \"a//b\": [1, 2,], // one\n /* two, */ \"c\\\"\": \"/*\", }";
    let value: Value = serde_json::from_str(&plain_json(text)).unwrap();
    assert_eq!(value, serde_json::json!({ "a//b": [1, 2], "c\"": "/*" }));
}
