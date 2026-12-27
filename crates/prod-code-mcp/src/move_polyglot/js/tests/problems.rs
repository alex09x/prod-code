/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a move cannot do, and what it would break.

use super::*;

const B: &str = "export const b = 2;\n";

#[test]
fn a_move_without_a_sane_result_is_refused() {
    let from = |a: &str, b: &str| refused(&[("a.js", a), ("b.js", b)], "take", "b.js");
    for (a, b, why) in [
        (
            "export const take = 7, other = 1;\n",
            B,
            "line 1 of a.js declares take, other together. Give each a declaration of its own first",
        ),
        (
            "export const other = 1; export const take = 7;\n",
            B,
            "`take` shares a line of a.js with other code. Separate them first",
        ),
        (
            "// We export all of these\nconst os = require(\"os\");\nfunction take() {}\nmodule.exports = { take };\n",
            B,
            "cannot move `take`: a.js is a CommonJS module, and a move writes `import` and `export`",
        ),
        (
            A,
            "const os = require(\"os\");\n",
            "cannot move `take`: b.js is a CommonJS module, and a move writes `import` and `export`",
        ),
        (
            A,
            "export async function take() {}\n",
            "b.js already declares `take`",
        ),
        (
            A,
            "import { take } from \"./c.js\";\n",
            "b.js already declares `take`",
        ),
        (
            "export default function take() {}\n",
            "export default 1;\n",
            "b.js already exports `default`",
        ),
        (
            A,
            "import { take as pull } from \"./a.js\";\npull();\n",
            "b.js calls `take` by the name `pull`. Give it one name first",
        ),
        (
            "export const f = () => { const take = 1; };\n",
            B,
            "`take` is inside `f`, and a move takes what is at the top of a file",
        ),
        ("export function take( {\n", B, "cannot read a.js as code: "),
    ] {
        let said = from(a, b);
        assert!(said.starts_with(why), "{said}");
    }
    let types = "export type take = 1;\nexport const x = 1;\nexport const take = 2;\n";
    assert_eq!(
        refused(&[("a.ts", types)], "take", "b.ts"),
        "`take` is declared at line 1 of a.ts too. Put these declarations next to each other first"
    );
    let global = [
        ("a.ts", "export interface take {}\n"),
        ("globals.d.ts", "declare const V: 1;\n"),
    ];
    assert!(refused(&global, "take", "globals.d.ts").contains("is known in every file"));
}

#[test]
fn a_name_that_means_another_thing_there_is_told() {
    let a = "const limit = 3;\nexport const take = () => limit;\nexport const x = limit;\n";
    // It would mean another one there.
    let b = "const limit = 500;\nexport const b = limit;\n";
    assert_eq!(
        broken(&[("a.js", a), ("b.js", b)], "take", "b.js"),
        ["`limit` is another one in b.js than in a.js"]
    );
    let one = "import { deep } from \"./one.js\";\nexport const take = () => deep;\n";
    let two = "import { deep } from \"./two.js\";\nexport const b = deep;\n";
    let lib = "export const deep = 1;\n";
    let files = [
        ("a.js", one),
        ("b.js", two),
        ("one.js", lib),
        ("two.js", lib),
    ];
    assert_eq!(
        broken(&files, "take", "b.js"),
        ["`deep` is another one in b.js than in a.js"]
    );
    // By another way it is the same.
    let two = [
        ("a.js", one),
        ("b.js", two),
        ("one.js", lib),
        ("two.js", "export * from \"./one.js\";\n"),
    ];
    assert_eq!(moved(&two, "take", "b.js").len(), 2);
}

#[test]
fn a_use_that_cannot_follow_is_told() {
    let told = |text: &str| {
        broken(
            &[("a.js", A), ("b.js", B), ("use.js", text)],
            "take",
            "b.js",
        )
    };
    let of = |what: &str, place: &str| {
        vec![format!(
            "this use of a.js does not follow: {what} (use.js:{place})"
        )]
    };
    let whole = "import * as a from \"./a.js\";\n";
    for (text, what, place) in [
        (
            "const { take } = require(\"./a.js\");\n",
            "it is loaded at run time",
            "1:18",
        ),
        (
            "const a = await import(/* a */ \"./a.js\");\na.take();\n",
            "it is loaded at run time",
            "1:17",
        ),
        (
            "const load = createRequire(import.meta.url);\nconst { take } = load(\"./a.js\");\n",
            "it is loaded at run time",
            "2:18",
        ),
        (
            &format!("{whole}const {{ take }} = a;\n"),
            "it is taken from `a`",
            "2:18",
        ),
        (
            &format!("{whole}a[\"take\"]();\n"),
            "it is taken from `a`",
            "2:1",
        ),
        (
            &format!("{whole}export default {{ ...a }};\n"),
            "`a` is used as a whole",
            "2:21",
        ),
        (
            &format!("{whole}const take = a.take;\n"),
            "`a.take`",
            "2:14",
        ),
        (
            "export * as a from \"./a.js\";\n",
            "others get it as `a.take`",
            "1:1",
        ),
    ] {
        assert_eq!(told(text), of(what, place), "{text}");
    }
    assert_eq!(told(&format!("{whole}a.other();\n")), Vec::<String>::new());
    assert_eq!(
        told("const { other } = require(\"./a.js\");\n"),
        Vec::<String>::new()
    );
    assert_eq!(
        told("// const { take } = require(\"./a.js\");\n"),
        Vec::<String>::new()
    );
    assert_eq!(
        told("describe.each([1])(\"./a.js\", (take) => take);\n"),
        Vec::<String>::new()
    );
}

/// The test sent real mail: what it silences is in another file now.
#[test]
fn a_mock_counts_for_a_test_that_loads_the_item() {
    let told = |test: &str| {
        let files = [
            ("a.js", A),
            ("b.js", B),
            (
                "use.js",
                "import { take } from \"./a.js\";\nexport const used = take;\n",
            ),
            (
                "idle.js",
                "import { other } from \"./a.js\";\nexport const idle = other;\n",
            ),
            ("x.test.js", test),
        ];
        broken(&files, "take", "b.js")
    };
    let (used, idle) = ("import \"./use.js\";\n", "import \"./idle.js\";\n");
    let (whole, some) = (
        "vi.mock(\"./a.js\");\n",
        "vi.mock(\"./a.js\", () => ({ take: 1 }));\n",
    );
    let of = |what: &str| format!("this use of a.js does not follow: {what} (x.test.js:2:1)");
    assert_eq!(
        told(&format!("{used}{whole}")),
        [of("a mock takes the place of the whole file")]
    );
    assert_eq!(
        told(&format!("{used}{some}")),
        [of("a mock takes the place of the file")]
    );
    // It has nothing to do with the item.
    assert_eq!(told(&format!("{idle}{whole}")), Vec::<String>::new());
    assert_eq!(told(&format!("{idle}{some}")), Vec::<String>::new());
    let other = some.replace("take", "other");
    assert_eq!(told(&format!("{used}{other}")), Vec::<String>::new());
}

#[test]
fn a_file_that_nobody_can_change_is_told() {
    let template = "import { take } from \"./a.js\";\nexport const {{ name }} = take();\n";
    let alias = "import { take } from \"~/src/a.js\";\n";
    let files = [
        ("src/a.js", A),
        ("src/template.js", template),
        ("src/use.js", alias),
    ];
    let told = broken(&files, "take", "src/b.js");
    assert!(
        told[0].starts_with("this file cannot be read, and it has the item: "),
        "{told:?}"
    );
    assert_eq!(
        told[1],
        "`~/src/a.js` can be src/a.js, and no settings tell (src/use.js:1:1)"
    );
    assert_eq!(told.len(), 2, "{told:?}");
}

#[test]
fn what_javascript_says_when_it_runs_is_said_before() {
    let assigned = "let take = 0;\nexport const other = () => { take += 1; };\n";
    assert_eq!(
        broken(&[("a.js", assigned)], "take", "b.js"),
        ["it assigns to `take`, which is an import now (a.js)"]
    );
    // It was wrong before, and is no matter of the move.
    let files = [
        ("a.js", A),
        (
            "use.js",
            "import { gone, take } from \"./a.js\";\nnone();\n",
        ),
    ];
    assert_eq!(moved(&files, "take", "b.js").len(), 3);
}
