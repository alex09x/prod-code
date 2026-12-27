/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::path::Path;

use crate::parameter_object::Language;

use super::imports::{carry_imports_polyglot, insert_or_merge_ts_import, update_source_imports};

use Language::{C, Cpp, Go, Java, Rust, Swift, TypeScript};

#[test]
fn ts_import_insert_or_merge_table() {
    let cases: &[(&str, &str, &str, &str, bool)] = &[
        (
            "const a = 1;\n",
            "B",
            "./b",
            "import { B } from \"./b\";\n\nconst a = 1;\n",
            true,
        ),
        (
            "// Of a.\nconst a = 1;\n",
            "B",
            "./b",
            "import { B } from \"./b\";\n\n// Of a.\nconst a = 1;\n",
            true,
        ),
        (
            "import { A } from \"./b\";\nuse(A);\n",
            "B",
            "./b",
            "import { A, B } from \"./b\";\nuse(A);\n",
            true,
        ),
        (
            "import {} from \"./b\";\n",
            "B",
            "./b",
            "import { B } from \"./b\";\n",
            true,
        ),
        (
            "import { B } from \"./b\";\n",
            "B",
            "./b",
            "import { B } from \"./b\";\n",
            false,
        ),
        (
            "import B from \"./b\";\n",
            "B",
            "./b",
            "import B from \"./b\";\n",
            false,
        ),
        (
            "import * as ns from \"./b\";\n",
            "B",
            "./b",
            "import * as ns from \"./b\";\nimport { B } from \"./b\";\n",
            true,
        ),
        // a longer specifier that merely starts with the wanted one is another module
        (
            "import { A } from \"./bar\";\nuse(A);\n",
            "B",
            "./b",
            "import { A } from \"./bar\";\nimport { B } from \"./b\";\nuse(A);\n",
            true,
        ),
    ];
    for (idx, (content, sym, rel, expected, changed)) in cases.iter().enumerate() {
        let got = insert_or_merge_ts_import(content, Path::new("a.ts"), sym, rel);
        assert_eq!(got, (expected.to_string(), *changed), "case {idx}");
    }
}

fn carry(lang: Language, source: &str, item: &str, target: &str) -> (String, Vec<String>) {
    carry_imports_polyglot(source, item, target, lang)
}

#[test]
fn carry_go_swift_cpp_java_rust() {
    let (out, notes) = carry(
        Go,
        "",
        "func f() { fmt.Println(strings.TrimSpace(x)) }",
        "package p\n",
    );
    assert_eq!(out, "package p\n\nimport \"strings\"\n\nimport \"fmt\"\n");
    assert_eq!(
        notes,
        vec![
            "carried import \"fmt\"".to_string(),
            "carried import \"strings\"".to_string()
        ]
    );
    let (out, notes) = carry(Go, "", "fmt.Println(1)", "package p\nimport \"fmt\"\n");
    assert_eq!(
        (out.as_str(), notes.len()),
        ("package p\nimport \"fmt\"\n", 0)
    );

    let (out, notes) = carry(
        Swift,
        "import Foundation\nimport UIKit\nlet x = 1\n",
        "",
        "import UIKit\nstruct S {}\n",
    );
    assert_eq!(out, "import Foundation\nimport UIKit\nstruct S {}\n");
    assert_eq!(notes, vec!["carried `import Foundation`".to_string()]);

    let (out, notes) = carry(
        Cpp,
        "#include <vector>\n#include \"a.h\"\nint x;",
        "",
        "int y;\n",
    );
    assert_eq!(out, "#include \"a.h\"\n#include <vector>\nint y;\n");
    assert_eq!(notes.len(), 2);
    let (out, _) = carry(C, "#include <stdio.h>\n", "", "#include <stdio.h>\n");
    assert_eq!(out, "#include <stdio.h>\n");

    let (out, notes) = carry(Java, "import java.util.List;\n", "", "class A {}\n");
    assert_eq!(out, "import java.util.List;\nclass A {}\n");
    assert_eq!(notes, vec!["carried `import java.util.List;`".to_string()]);

    let (out, notes) = carry(Rust, "use a::b;\n", "b()", "fn main() {}\n");
    assert_eq!((out.as_str(), notes.len()), ("fn main() {}\n", 0));
}

fn update(lang: Language, text: &str, name: &str) -> (String, Option<String>) {
    let ext = match lang {
        TypeScript => "ts",
        _ => "ext",
    };
    update_source_imports(
        text,
        name,
        Path::new(&format!("/w/src/a.{ext}")),
        Path::new(&format!("/w/src/b.{ext}")),
        Path::new("/w"),
        lang,
    )
    .unwrap()
}

#[test]
fn update_source_imports_by_language() {
    let (text, note) = update(Cpp, "int x = foo();\n", "foo");
    assert_eq!(text, "#include \"b.ext\"\nint x = foo();\n");
    assert_eq!(note.as_deref(), Some("included \"b.ext\""));
    let (same, note) = update(C, "#include \"b.ext\"\nfoo();\n", "foo");
    assert_eq!(
        (same.as_str(), note),
        ("#include \"b.ext\"\nfoo();\n", None)
    );

    let (text, note) = update(Swift, "foo()\n", "foo");
    assert_eq!(
        (text.as_str(), note.as_deref()),
        ("foo()\n", Some("same module: direct access"))
    );
    for lang in [Rust, Java] {
        assert_eq!(
            update(lang, "foo()\n", "foo"),
            ("foo()\n".to_string(), None)
        );
    }
    // a name the source never mentions leaves it untouched
    assert_eq!(update(Cpp, "x = 1\n", "foo"), ("x = 1\n".to_string(), None));
}

#[test]
fn update_go_source_imports_same_and_cross_package() {
    let temp = tempfile::Builder::new().prefix("imp").tempdir().unwrap();
    let root = temp.path();
    std::fs::write(root.join("go.mod"), "module example.test/m\n").unwrap();
    std::fs::create_dir_all(root.join("lib")).unwrap();
    std::fs::create_dir_all(root.join("util")).unwrap();
    std::fs::write(root.join("lib/lib.go"), "package lib\n").unwrap();
    std::fs::write(root.join("lib/more.go"), "package lib\n").unwrap();
    std::fs::write(root.join("util/u.go"), "package util\n").unwrap();
    let text = "package lib\n\nfunc g() { Foo() }\n";

    let (same, note) = update_source_imports(
        text,
        "Foo",
        &root.join("lib/lib.go"),
        &root.join("lib/more.go"),
        root,
        Go,
    )
    .unwrap();
    assert_eq!(same, text);
    assert_eq!(note.as_deref(), Some("same package `lib`: direct access"));

    let (cross, note) = update_source_imports(
        text,
        "Foo",
        &root.join("lib/lib.go"),
        &root.join("util/u.go"),
        root,
        Go,
    )
    .unwrap();
    assert_eq!(
        cross,
        "package lib\n\nimport \"example.test/m/util\"\n\nfunc g() { util.Foo() }\n"
    );
    assert_eq!(note.as_deref(), Some("imported \"example.test/m/util\""));
}
