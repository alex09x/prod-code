/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::code::Code;
use super::imports::ImportEdit;
use super::spans::splice;
use serde_json::{Value, json};

fn edited(rel: &str, source: &str, edit: Value) -> anyhow::Result<String> {
    let edit: ImportEdit = serde_json::from_value(edit).unwrap();
    let spans = edit.spans(&Code::new(rel, source)?)?;
    splice(rel, source, &spans)
}

fn added(rel: &str, source: &str, import: &str) -> anyhow::Result<String> {
    edited(
        rel,
        source,
        json!({"op":"add_import","path":rel,"import":import}),
    )
}

fn removed(rel: &str, source: &str, import: &str, name: Option<&str>) -> anyhow::Result<String> {
    let mut edit = json!({"op":"remove_import","path":rel,"import":import});
    if let Some(name) = name {
        edit["name"] = json!(name);
    }
    edited(rel, source, edit)
}

#[test]
fn an_import_goes_below_the_ones_there_are() {
    // `^` marks where the import is expected, on a line of its own.
    for (rel, marked, import) in [
        ("a.rs", "//! D.\nuse a::B;\n^\n\nfn f() {}\n", "use c::D;"),
        (
            "a.rs",
            "#![allow(x)]\nmod m;\n\n#[cfg(unix)]\nuse a::B;\n^\nfn f() {}\n",
            "use c::D;",
        ),
        (
            "a.go",
            "package a\n\nimport (\n\t\"fmt\"\n\n\tx \"y/z\" // why\n\t^\n)\n",
            "\"os\"",
        ),
        (
            "a.py",
            "from __future__ import annotations\n^\nif x:\n    import y\n",
            "import os",
        ),
        (
            "a.swift",
            "import A\n@testable import B\n^\n\nlet x = 1\n",
            "import C",
        ),
    ] {
        let line = marked.lines().find(|line| line.ends_with('^')).unwrap();
        let source = marked.replace(&format!("{line}\n"), "");
        let expected = marked.replace('^', import);
        assert_eq!(added(rel, &source, import).unwrap(), expected, "{rel}");
    }
}

#[test]
fn the_first_import_goes_below_what_has_to_stay_on_top() {
    for (rel, marked, import) in [
        ("a.rs", "//! D.\n\n^\n\n/// F.\nfn f() {}\n", "use c::D;"),
        ("a.go", "package a\n\n^\n\nfunc f() {}\n", "import \"os\""),
        (
            "a.h",
            "#ifndef A\n#define A\n\n^\n\nint f();\n#endif\n",
            "#include <b>",
        ),
        ("a.py", "^\n", "import os"),
    ] {
        let source = marked.replace("^\n\n", "").replace("^\n", "");
        let expected = marked.replace('^', import);
        assert_eq!(added(rel, &source, import).unwrap(), expected, "{rel}");
    }
    let python = added("a.py", "\"\"\"Doc.\"\"\"\ndef f(): ...\n", "import os").unwrap();
    assert_eq!(python, "\"\"\"Doc.\"\"\"\n\nimport os\n\ndef f(): ...\n");
    let directive = added(
        "a.ts",
        "'use client'\nconst a = import('x');\n",
        "import b from 'b';",
    )
    .unwrap();
    assert_eq!(
        directive,
        "'use client'\n\nimport b from 'b';\n\nconst a = import('x');\n"
    );
}

#[test]
fn an_import_that_is_there_or_is_none_is_refused() {
    let known = added("a.go", "package a\n\nimport \"os\"\n", "os").unwrap_err();
    assert!(known.to_string().contains("already"), "{known}");
    assert!(added("a.rs", "", "std::fmt").is_err());
    assert!(added("a.proto", "", "import \"x\";").is_err());
}

#[test]
fn an_import_is_removed_whole_or_by_a_name() {
    for (rel, source, import, name, expected) in [
        (
            "a.rs",
            "use a::{B, c::{D, E}, F};\n",
            "use a::{B, c::{D, E}, F};",
            Some("B"),
            "use a::{c::{D, E}, F};\n",
        ),
        (
            "a.rs",
            "use a::{B, F};\n",
            "use a::{B, F}",
            Some("F"),
            "use a::{B};\n",
        ),
        (
            "a.rs",
            "use a::B;\nuse c::D;\n",
            "use a::B;",
            None,
            "use c::D;\n",
        ),
        (
            "a.go",
            "import (\n\t\"fmt\"\n\t\"os\"\n)\n",
            "os",
            None,
            "import (\n\t\"fmt\"\n)\n",
        ),
        (
            "a.py",
            "from a import (\n    b,\n    c,\n)\n",
            "from a import ( b, c, )",
            Some("c"),
            "from a import (\n    b,\n)\n",
        ),
        (
            "a.py",
            "import a, b\n",
            "import a, b",
            Some("b"),
            "import a\n",
        ),
        (
            "a.py",
            "from a import b as c\nx = 1\n",
            "from a import b as c",
            Some("b"),
            "x = 1\n",
        ),
        (
            "a.ts",
            "import {\n  A,\n  type B\n} from 'x';\n",
            "import { A, type B } from \"x\";",
            Some("A"),
            "import {\n  type B\n} from 'x';\n",
        ),
    ] {
        let out = removed(rel, source, import, name).unwrap();
        assert_eq!(out, expected, "{rel} {source}");
    }
}

#[test]
fn a_removal_that_would_take_more_than_the_name_is_refused() {
    for (rel, source, import, name) in [
        (
            "a.ts",
            "import D, { A } from 'x';\n",
            "import D, { A } from 'x';",
            Some("A"),
        ),
        ("a.rs", "#[cfg(unix)]\nuse a::B;\n", "use a::B;", None),
        ("a.rs", "use a::B;\n", "use a::C;", None),
        ("a.rs", "use a::{B};\n", "use a::{B};", Some("C")),
    ] {
        assert!(removed(rel, source, import, name).is_err(), "{source}");
    }
}
