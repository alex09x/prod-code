/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! Two files that declare the same thing in the same words.

use super::*;

/// The new file `b.ts` when `take` of `a.ts` uses `it`, or why that is refused.
fn told(a: &str, b: &str) -> (String, Vec<String>) {
    let mut moved = moves(&[("a.ts", a), ("b.ts", b)], "take", "b.ts").unwrap();
    (
        moved.texts.remove("b.ts").unwrap_or_default(),
        moved.problems,
    )
}

/// "`Json` is another one in b.ts than in a.ts", though both said the same.
#[test]
fn the_same_words_are_the_same_thing() {
    for (declared, used) in [
        ("type It = string | number | null | It[];\n", "(x: It) => x"),
        ("interface It { name: string }\n", "(x: It) => x.name"),
        (
            "function it(x: string) {\n  return x.trim();\n}\n",
            "() => it(\"a\")",
        ),
        ("const it = (x: string) => x.trim();\n", "() => it(\"a\")"),
        ("const it = 5;\n", "() => it"),
        ("const it = /^a+$/;\n", "(x: string) => it.test(x)"),
        (
            "const LIMIT = 3;\nconst it = (x: number) => x > LIMIT;\n",
            "() => it(1)",
        ),
    ] {
        let a = format!("{declared}export const take = {used};\nexport const other = {used};\n");
        let b = format!(
            "// The same.\n{}",
            declared.replace("const it", "export const it")
        );
        let (text, problems) = told(&a, &b);
        assert_eq!(problems, Vec::<String>::new(), "{declared}");
        assert_eq!(text, format!("{b}\nexport const take = {used};\n"));
    }
    let a = "type It = string;\nexport const take = (x: It) => x;\n";
    let notes = moves(
        &[("a.ts", a), ("b.ts", "type It = string;\n")],
        "take",
        "b.ts",
    );
    assert_eq!(
        notes.unwrap().notes,
        [
            "the item uses `It` of b.ts, which says the same as that of a.ts, where nothing uses it now"
        ]
    );
}

/// An object is another one each time that it is made, and a name can mean another thing.
#[test]
fn other_things_in_the_same_words_are_told() {
    let is_told = "`it` is another one in b.ts than in a.ts";
    for (a, b) in [
        ("const it = {};\n", "const it = {};\n"),
        ("const it = Symbol();\n", "const it = Symbol();\n"),
        ("let it = 1;\n", "let it = 1;\n"),
        ("const it = /a/g;\n", "const it = /a/g;\n"),
        ("const it = 5;\n", "const it = 6;\n"),
        ("class it {}\n", "class it {}\n"),
        ("enum it { A }\n", "enum it { A }\n"),
        (
            "const MAX = 1;\nconst it = () => MAX;\n",
            "const MAX = 2;\nconst it = () => MAX;\n",
        ),
        (
            "import { max } from \"./c\";\nconst it = () => max;\n",
            "import { max } from \"./d\";\nconst it = () => max;\n",
        ),
    ] {
        let a = format!("{a}export const take = () => it;\n");
        let c = ("c.ts", "export const max = 1;\n");
        let d = ("d.ts", "export const max = 2;\n");
        let files = [("a.ts", a.as_str()), ("b.ts", b), c, d];
        assert_eq!(broken(&files, "take", "b.ts"), [is_told], "{b}");
    }
}
