/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The file that an item leaves.

use super::*;

/// `a` once `take` has gone to `b.js`.
fn leaves(a: &str) -> String {
    moved(&[("a.js", a), ("b.js", "")], "take", "b.js")
        .remove("a.js")
        .unwrap()
}

const TAKE: &str = "export function take() {}\n";
const USE: &str = "export const other = () => take();\n";
const IMPORT: &str = "import { take } from \"./b.js\";\n";
/// The same as the only one in a file.
const FIRST: &str = "import { take } from \"./b.js\";\n\n";

/// It was written into the comment or cut it apart, and a character of two bytes ended the client.
#[test]
fn an_import_comes_below_the_header_of_a_file() {
    for header in [
        "",
        "// All rights\n// are reserved: Copyright 2020\n",
        "// one\n\n",
        "/*\nCopyright 2020 Он\n\nLicensed under that.\n*/\n",
        "/** @license MIT */\n\n",
        "#!/usr/bin/env node\n",
        "#!/usr/bin/env node\n/* one */\n",
        "\"use client\";\n\n",
        "// Магазин\n// и берёт\n\"use strict\";\n\n",
    ] {
        let after = format!("{header}{FIRST}{USE}");
        assert_eq!(leaves(&format!("{header}{USE}{TAKE}")), after);
        let crlf = |text: &str| text.replace('\n', "\r\n");
        assert_eq!(leaves(&crlf(&format!("{header}{USE}{TAKE}"))), crlf(&after));
    }
    let directive = "\"use client\";\n";
    assert_eq!(
        leaves(&format!("{directive}{USE}{TAKE}")),
        format!("{directive}\n{FIRST}{USE}")
    );
    // What is said about the next function stays with it.
    for doc in ["/** The other one. */\n", "// The other\n// one.\n"] {
        assert_eq!(
            leaves(&format!("{doc}{USE}{TAKE}")),
            format!("{FIRST}{doc}{USE}")
        );
        let both = format!("// one\n\n{doc}{USE}{TAKE}");
        assert_eq!(leaves(&both), format!("// one\n\n{FIRST}{doc}{USE}"));
    }
}

/// The mark went along with the item, into the middle of the new file.
#[test]
fn a_byte_order_mark_stays_in_front_of_its_file() {
    let a = format!("\u{feff}{TAKE}\n{USE}");
    let files = [
        ("a.js", a.as_str()),
        ("b.js", "\u{feff}export const b = 2;\n"),
    ];
    let texts = moved(&files, "take", "b.js");
    assert_eq!(texts["a.js"], format!("\u{feff}{FIRST}{USE}"));
    assert_eq!(
        texts["b.js"],
        format!("\u{feff}export const b = 2;\n\n{TAKE}")
    );
    assert_eq!(moved(&files[..1], "take", "b.js")["b.js"], TAKE);
}

/// One in front of it can set something up that the new file needs.
#[test]
fn an_import_comes_behind_the_others() {
    assert_eq!(
        leaves(&format!(
            "import \"node:fs\";\nimport x from \"x\"; // why\n\n{USE}{TAKE}"
        )),
        format!("import \"node:fs\";\nimport x from \"x\"; // why\n{IMPORT}\n{USE}")
    );
}

#[test]
fn an_import_is_there_only_for_a_use() {
    // These are none, or are one in spite of their looks.
    assert_eq!(
        leaves(&format!("const names = [\"take\"]; // take\n{TAKE}")),
        "const names = [\"take\"]; // take\n"
    );
    let used = "class A {\n  #size = take();\n}\n";
    assert_eq!(leaves(&format!("{used}{TAKE}")), format!("{FIRST}{used}"));
    // The name is in the path of the new file.
    let app = "import { Group } from \"./Button.js\";\nexport const App = () => Button(Group);\nexport function Button() {}\n";
    let files = [("App.js", app), ("Button.js", "export const Group = 1;\n")];
    assert_eq!(
        moved(&files, "Button", "Button.js")["App.js"],
        "import { Group, Button } from \"./Button.js\";\nexport const App = () => Button(Group);\n"
    );
}

#[test]
fn what_only_the_item_used_goes_with_it() {
    let a = "import { deep, wide } from \"./lib.js\";\nimport fs from \"node:fs\";\nimport * as path from \"node:path\";\n\nexport function take() {\n  return deep(fs, path);\n}\n\nexport const other = wide;\n";
    let files = [
        ("a.js", a),
        ("lib.js", "export const deep = 1;\nexport const wide = 2;\n"),
    ];
    let texts = moved(&files, "take", "b.js");
    assert_eq!(
        texts["a.js"],
        "import { wide } from \"./lib.js\";\n\nexport const other = wide;\n"
    );
    assert_eq!(
        texts["b.js"],
        "import { deep } from \"./lib.js\";\nimport fs from \"node:fs\";\nimport * as path from \"node:path\";\n\nexport function take() {\n  return deep(fs, path);\n}\n"
    );
}

#[test]
fn a_list_at_the_end_loses_the_item() {
    let a = "function take() {}\nconst other = 1;\nexport { take, other };\n";
    let use_it = "import { take, other } from \"./a.js\";\n";
    let files = [
        ("a.js", a),
        ("use.js", use_it),
        ("b.js", "export const b = 2;\n"),
    ];
    let texts = moved(&files, "take", "b.js");
    assert_eq!(texts["a.js"], "const other = 1;\nexport { other };\n");
    assert_eq!(
        texts["b.js"],
        "export const b = 2;\n\nexport function take() {}\n"
    );
    assert_eq!(
        texts["use.js"],
        "import { other } from \"./a.js\";\nimport { take } from \"./b.js\";\n"
    );
    // Under another name it stays there, for those who know it by that.
    let a = "function take() {}\nexport { take as pull };\n";
    let files = [
        ("a.js", a),
        ("use.js", "import { pull } from \"./a.js\";\n"),
    ];
    let texts = moved(&files, "take", "b.js");
    assert_eq!(
        texts["a.js"],
        "import { take } from \"./b.js\";\n\nexport { take as pull };\n"
    );
    assert_eq!(texts.len(), 2, "{texts:?}");
}

/// The compiler said that it is no module any more, in a file that nobody had checked.
#[test]
fn an_empty_file_in_typescript_stays_a_module() {
    let a = "export function take() {\n  return 7;\n}\n";
    let star = "export * from \"./a\";\n";
    let files = [
        ("a.ts", a),
        ("b.ts", "export const b = 2;\n"),
        ("index.ts", star),
    ];
    let texts = moved(&files, "take", "b.ts");
    assert_eq!(texts["a.ts"], "export {};\n");
    assert_eq!(
        texts["index.ts"],
        "export * from \"./a\";\nexport { take } from \"./b\";\n"
    );
    assert_eq!(moved(&files[..2], "take", "b.ts")["a.ts"], "");
}

/// The ending came from the first import, whatever that was.
#[test]
fn a_path_ends_as_the_others_of_a_script_do() {
    let path = |a: &str, old: &str, new: &str, lib: &str| {
        let a = format!("{a}{TAKE}{USE}");
        let texts = moved(&[(old, &a), (lib, "export const deep = 1;\n")], "take", new);
        let line = texts[old].lines().find(|it| it.contains("take")).unwrap();
        line.split('"').nth(1).unwrap().to_string()
    };
    let json = "import config from \"./config.json\" with { type: \"json\" };\nconfig();\n";
    assert_eq!(path(json, "a.js", "b.js", "config.json"), "./b.js");
    let deep = |name: &str| format!("import {{ deep }} from \"{name}\";\ndeep();\n");
    assert_eq!(
        path(&deep("./lib.js"), "a.jsx", "b.jsx", "lib.js"),
        "./b.jsx"
    );
    assert_eq!(path(&deep("./lib"), "a.ts", "b.ts", "lib.ts"), "./b");
    assert_eq!(path(&deep("./lib.js"), "a.ts", "b.ts", "lib.ts"), "./b.js");
    assert_eq!(path(&deep("./lib.ts"), "a.ts", "b.ts", "lib.ts"), "./b.ts");
    assert_eq!(path("", "a.ts", "b.ts", "lib.ts"), "./b");
    assert_eq!(path("", "a.js", "b.js", "lib.js"), "./b.js");
}
