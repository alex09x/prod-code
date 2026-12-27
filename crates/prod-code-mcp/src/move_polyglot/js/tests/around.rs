/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The files that have an item from the one that it leaves.

use super::*;

/// `text` of `use.js` beside `a.js` once `take` has gone from there to `b.js`.
fn follows(text: &str) -> String {
    let files = [("src/a.js", A), ("src/use.js", text), ("src/b.js", "")];
    moved(&files, "take", "src/b.js")
        .remove("src/use.js")
        .unwrap_or("-".to_string())
}

#[test]
fn an_import_goes_on_from_the_new_file_as_it_is() {
    for (before, after) in [
        (
            "import { take } from \"./a.js\";\ntake();\n",
            "import { take } from \"./b.js\";\ntake();\n",
        ),
        (
            "import { take as pull, other } from './a.js' // both\npull(other)\n",
            "import { other } from './a.js' // both\nimport { take as pull } from './b.js'\npull(other)\n",
        ),
        (
            "import {\n  other, // stays\n  take, // goes\n} from \"./a.js\";\n",
            "import {\n  other, // stays\n} from \"./a.js\";\nimport { take } from \"./b.js\"; // goes\n",
        ),
        (
            "import {\n  take,\n  // stays\n  other,\n} from \"./a.js\";\n",
            "import {\n  // stays\n  other,\n} from \"./a.js\";\nimport { take } from \"./b.js\";\n",
        ),
        (
            "import {\n  take /* goes */,\n  other,\n} from \"./a.js\";\nimport {\n  one, // stays\n} from \"./b.js\";\n",
            "import {\n  other,\n} from \"./a.js\";\nimport {\n  one, // stays\n  take, /* goes */\n} from \"./b.js\";\n",
        ),
        (
            "import {\n  take, // goes\n  other,\n} from \"./a.js\"; other();\n",
            "import {\n  other,\n} from \"./a.js\";\nimport { take } from \"./b.js\"; other();\n",
        ),
        (
            "import { take, take as again } from \"./a.js\";\n",
            "import { take, take as again } from \"./b.js\";\n",
        ),
        (
            "export { take, other } from \"./a.js\";\r\nexport const x = 1;\r\n",
            "export { other } from \"./a.js\";\r\nexport { take } from \"./b.js\";\r\nexport const x = 1;\r\n",
        ),
        (
            "export { take as default } from \"./a.js\";\n",
            "export { take as default } from \"./b.js\";\n",
        ),
        // Types of Flow, which plain JavaScript does not have.
        (
            "// @flow\nimport { take } from \"./a.js\";\nconst n: number = take();\n",
            "// @flow\nimport { take } from \"./b.js\";\nconst n: number = take();\n",
        ),
        ("import { other } from \"./a.js\";\nmap.take(1);\n", "-"),
        ("import { take } from \"./ab.js\";\n", "-"),
        ("import { take } from \"a\";\n", "-"),
        ("// import { take } from \"./a.js\";\n", "-"),
        (
            "const text = `\nimport { take } from \"./a.js\";\n`;\n",
            "-",
        ),
    ] {
        assert_eq!(follows(before), after, "{before}");
    }
}

/// These were refused, or broke the program.
#[test]
fn a_use_through_the_whole_module_gets_an_import() {
    assert_eq!(
        follows("import * as a from \"./a.js\";\na.take(a.other());\n"),
        "import * as a from \"./a.js\";\nimport { take } from \"./b.js\";\ntake(a.other());\n"
    );
    assert_eq!(
        follows("import * as a from \"./a.js\";\n\na.take();\n"),
        "import { take } from \"./b.js\";\n\ntake();\n"
    );
    // In markup only a name with a capital is that of a component.
    let a = "export const Take = () => 1;\nexport const take = () => 1;\n";
    let user = "import * as a from \"./a.jsx\";\n\nexport const x = <a.Take b={1}>c</a.Take>;\n";
    let files = [("a.jsx", a), ("use.jsx", user)];
    assert_eq!(
        moved(&files, "Take", "b.jsx")["use.jsx"],
        "import { Take } from \"./b.jsx\";\n\nexport const x = <Take b={1}>c</Take>;\n"
    );
    let user = "import * as a from \"./a.jsx\";\n\nexport const x = <a.take />;\n";
    let files = [("a.jsx", a), ("use.jsx", user)];
    assert_eq!(
        broken(&files, "take", "b.jsx"),
        ["this use of a.jsx does not follow: it is taken from `a` (use.jsx:3:19)"]
    );
}

#[test]
fn an_import_joins_the_one_that_is_there() {
    let files = [
        ("a.js", A),
        ("b.js", "export const b = 2;\n"),
        (
            "use.js",
            "import { b } from \"./b.js\";\nimport { other, take } from \"./a.js\";\n",
        ),
    ];
    assert_eq!(
        moved(&files, "take", "b.js")["use.js"],
        "import { b, take } from \"./b.js\";\nimport { other } from \"./a.js\";\n"
    );
    // Nothing else came from the old file.
    let user = "import { take } from \"./a.js\";\nimport { b } from \"./b.js\";\n";
    let files = [files[0], files[1], ("use.js", user)];
    assert_eq!(
        moved(&files, "take", "b.js")["use.js"],
        "import { b, take } from \"./b.js\";\n"
    );
    // A comment stands in front of the comma.
    let user = "import {\n  other, take } from \"./a.js\";\nimport {\n  b /* the first */,\n} from \"./b.js\";\n";
    let files = [files[0], files[1], ("use.js", user)];
    assert_eq!(
        moved(&files, "take", "b.js")["use.js"],
        "import {\n  other } from \"./a.js\";\nimport {\n  b /* the first */,\n  take,\n} from \"./b.js\";\n"
    );
}

/// A library lost the item, and nothing told so.
#[test]
fn a_file_goes_on_showing_the_item_to_others() {
    let shows = |star: &str| {
        let files = [
            ("a.ts", A),
            ("b.ts", "export const b = 2;\n"),
            ("index.ts", star),
        ];
        moved(&files, "take", "b.ts")
            .remove("index.ts")
            .unwrap_or("-".to_string())
    };
    assert_eq!(
        shows("export * from \"./a\";\nexport const c = 3;\n"),
        "export * from \"./a\";\nexport { take } from \"./b\";\nexport const c = 3;\n"
    );
    assert_eq!(
        shows("export type * from \"./a\";\n"),
        "export type * from \"./a\";\nexport type { take } from \"./b\";\n"
    );
    assert_eq!(
        shows("export * from \"./a\";\nexport * from \"./b\";\n"),
        "-"
    );
    // Its own one hides that of the star.
    assert_eq!(
        shows("export * from \"./a\";\nexport function take() {}\n"),
        "-"
    );
    // A type alone is not enough.
    assert_eq!(
        shows("export * from \"./a\";\nexport type * from \"./b\";\n"),
        "export * from \"./a\";\nexport { take } from \"./b\";\nexport type * from \"./b\";\n"
    );
    let both = "export * from \"./a\";\nexport { take } from \"./a\";\n";
    assert_eq!(
        shows(both),
        "export * from \"./a\";\nexport { take } from \"./b\";\n"
    );
}

#[test]
fn an_item_that_nobody_can_import_is_not_shown_to_them() {
    let a = "function take() {\n  return 7;\n}\nexport const other = () => take();\n";
    let files = [
        ("a.js", a),
        ("b.js", ""),
        ("index.js", "export * from \"./a.js\";\n"),
    ];
    let texts = moved(&files, "take", "b.js");
    assert_eq!(texts["b.js"], "export function take() {\n  return 7;\n}\n");
    assert_eq!(
        texts["a.js"],
        "import { take } from \"./b.js\";\n\nexport const other = () => take();\n"
    );
    assert_eq!(texts.len(), 2, "{texts:?}");
}

#[test]
fn a_default_export_goes_by_the_name_of_its_importer() {
    let follows = |a: &str, text: &str| {
        let files = [("a.js", a), ("use.js", text)];
        moved(&files, "take", "b.js").remove("use.js").unwrap()
    };
    let named = "export default function take() {}\nexport const other = 1;\n";
    for (before, after) in [
        (
            "import Any from \"./a.js\";\n",
            "import Any from \"./b.js\";\n",
        ),
        (
            "import Any, { other } from \"./a.js\";\n",
            "import { other } from \"./a.js\";\nimport Any from \"./b.js\";\n",
        ),
        (
            "import { default as any, other } from \"./a.js\";\n",
            "import { other } from \"./a.js\";\nimport { default as any } from \"./b.js\";\n",
        ),
        (
            "export { default } from \"./a.js\";\n",
            "export { default } from \"./b.js\";\n",
        ),
        (
            "import Any /* { two } */, { other } from \"./a.js\";\n",
            "import { other } from \"./a.js\";\nimport Any from \"./b.js\";\n",
        ),
    ] {
        assert_eq!(follows(named, before), after);
    }
    let both = "export default function take() {}\nexport { take };\n";
    let by_name = "import { take } from \"./a.js\";\n";
    let by_default = "import Any from \"./a.js\";\n";
    let files = [("a.js", both), ("one.js", by_name), ("two.js", by_default)];
    let texts = moved(&files, "take", "b.js");
    assert_eq!(
        texts["a.js"],
        "import take from \"./b.js\";\n\nexport { take };\n"
    );
    assert_eq!(texts["two.js"], "import Any from \"./b.js\";\n");
    assert_eq!(texts.len(), 3, "{texts:?}");
    // One without a name.
    let files = [
        ("a.js", "export default () => 7;\n"),
        ("use.js", "import seven from \"./a.js\";\n"),
    ];
    let texts = moved(&files, "=> 7", "b.js");
    assert_eq!(texts["b.js"], "export default () => 7;\n");
    assert_eq!(texts["use.js"], "import seven from \"./b.js\";\n");
}

#[test]
fn a_folder_is_a_name_of_its_index() {
    let files = [
        ("lib/index.js", A),
        ("lib/one.js", "import { take } from \".\";\n"),
        ("lib/two.js", "export { take } from './';\n"),
        ("lib/deep/three.js", "import { take } from \"../\";\n"),
        ("four.js", "import { take } from \"./lib\";\n"),
        ("five.js", "import { take } from \"./lib/index.js\";\n"),
    ];
    let texts = moved(&files, "take", "lib/b.js");
    assert_eq!(texts["lib/one.js"], "import { take } from \"./b\";\n");
    assert_eq!(texts["lib/two.js"], "export { take } from './b';\n");
    assert_eq!(
        texts["lib/deep/three.js"],
        "import { take } from \"../b\";\n"
    );
    assert_eq!(texts["four.js"], "import { take } from \"./lib/b\";\n");
    assert_eq!(texts["five.js"], "import { take } from \"./lib/b.js\";\n");
}

#[test]
fn every_script_of_the_checkout_is_read() {
    let files = [
        ("a.mjs", A),
        ("b.mjs", ""),
        ("use.mjs", "import { take } from \"./a.mjs\";\n"),
        (
            ".storybook/preview.js",
            "import { take } from \"../a.mjs\";\n",
        ),
        ("build/run.cts", "import { take } from \"../a.mjs\";\n"),
        (
            "node_modules/x/index.js",
            "import { take } from \"../../a.mjs\";\n",
        ),
    ];
    let texts = moved(&files, "take", "b.mjs");
    assert_eq!(texts["use.mjs"], "import { take } from \"./b.mjs\";\n");
    assert_eq!(
        texts[".storybook/preview.js"],
        "import { take } from \"../b.mjs\";\n"
    );
    assert_eq!(
        texts["build/run.cts"],
        "import { take } from \"../b.mjs\";\n"
    );
    assert_eq!(texts.len(), 5, "{texts:?}");
}

#[test]
fn an_alias_of_the_settings_stays_one() {
    let files = [
        ("src/lib/a.ts", A),
        (
            "tsconfig.json",
            "{ \"compilerOptions\": { \"paths\": { \"@/*\": [\"./src/*\"] } } }\n",
        ),
        ("src/use.ts", "import { take } from \"@/lib/a\";\n"),
        ("src/index.ts", "export * from \"@/lib/a\";\n"),
    ];
    let texts = moved(&files, "take", "src/lib/b.ts");
    assert_eq!(texts["src/use.ts"], "import { take } from \"@/lib/b\";\n");
    assert_eq!(
        texts["src/index.ts"],
        "export * from \"@/lib/a\";\nexport { take } from \"@/lib/b\";\n"
    );
}

/// `a.cjs` beside `a.js` is another file.
#[test]
fn a_file_with_nearly_the_same_name_is_another_one() {
    let files = [
        ("a.js", A),
        ("a.cjs", "exports.take = () => 70;\n"),
        ("use.js", "import { take } from \"./a.cjs\";\n"),
    ];
    assert_eq!(moved(&files, "take", "b.js").len(), 2);
}
