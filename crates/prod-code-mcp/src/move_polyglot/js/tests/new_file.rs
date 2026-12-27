/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The file that an item moves into.

use super::*;

/// `b` once `take` has come from `a`.
fn gets(a: &str, b: &str) -> String {
    let lib = ("lib/deep.js", "export const deep = 1;\n");
    let config = ("config.json", "{}\n");
    moved(&[("a.js", a), ("b.js", b), lib, config], "take", "b.js")
        .remove("b.js")
        .unwrap()
}

#[test]
fn the_item_arrives_with_an_export() {
    for (before, after) in [
        ("function take() {}\n", "export function take() {}\n"),
        ("function* take() {}\n", "export function* take() {}\n"),
        (
            "async function* take() {}\n",
            "export async function* take() {}\n",
        ),
        (
            "/** Takes. */ function take() {}\n",
            "/** Takes. */ export function take() {}\n",
        ),
        (
            "// Takes.\nconst take = 7; // seven\n",
            "// Takes.\nexport const take = 7; // seven\n",
        ),
        ("@dec\nclass take {}\n", "@dec\nexport class take {}\n"),
        (
            "export default class take {}\n",
            "export default class take {}\n",
        ),
    ] {
        assert_eq!(gets(&format!("export const x = 1;\n\n{before}"), ""), after);
    }
    for (before, after) in [
        (
            "abstract class take {}\n",
            "export abstract class take {}\n",
        ),
        (
            "declare function take(): number;\n",
            "export declare function take(): number;\n",
        ),
        (
            "const enum take { Red }\n",
            "export const enum take { Red }\n",
        ),
        (
            "function take(a: string): void;\nfunction take(a: number): void;\nfunction take(a: any) {}\n",
            "export function take(a: string): void;\nexport function take(a: number): void;\nexport function take(a: any) {}\n",
        ),
        (
            "export const take = { Red: 1 } as const;\nexport type take = keyof typeof take;\n",
            "export const take = { Red: 1 } as const;\nexport type take = keyof typeof take;\n",
        ),
    ] {
        let a = format!("export const x = 1;\n\n{before}");
        assert_eq!(moved(&[("a.ts", &a)], "take", "b.ts")["b.ts"], after);
    }
    let files = [
        ("a.js", "export const take$ = 7;\nexport const other = 1;\n"),
        ("use.js", "import { take$, other } from \"./a.js\";\n"),
    ];
    let texts = moved(&files, "take$", "b.js");
    assert_eq!(texts["b.js"], "export const take$ = 7;\n");
    assert_eq!(
        texts["use.js"],
        "import { other } from \"./a.js\";\nimport { take$ } from \"./b.js\";\n"
    );
}

#[test]
fn the_item_takes_along_what_it_imports() {
    assert_eq!(
        gets(
            "import config from \"./config.json\" with { type: \"json\" };\nexport function take() { return config; }\n",
            "export const b = 2;\n"
        ),
        "import config from \"./config.json\" with { type: \"json\" };\n\nexport const b = 2;\n\nexport function take() { return config; }\n"
    );
    // What the new file has already comes by the same name from the same place.
    let deep = "import { deep } from \"./lib/deep.js\";\n";
    assert_eq!(
        gets(
            &format!("{deep}export const take = () => deep;\n"),
            &format!("{deep}export const b = deep;\n")
        ),
        format!("{deep}export const b = deep;\n\nexport const take = () => deep;\n")
    );
    let files = [
        (
            "a.tsx",
            "import React from \"react\";\nimport { deep, type Shape } from \"./lib/deep\";\n\nexport const take = (s: Shape) => <b>{deep(s)}</b>;\n",
        ),
        (
            "lib/deep.ts",
            "export type Shape = 1;\nexport const deep = (s: Shape) => s;\n",
        ),
    ];
    assert_eq!(
        moved(&files, "take", "lib/b.tsx")["lib/b.tsx"],
        "import React from \"react\";\nimport { deep, type Shape } from \"./deep\";\n\nexport const take = (s: Shape) => <b>{deep(s)}</b>;\n"
    );
}

/// The statement stayed in the old file, and those who had the item from the new one saw no name.
#[test]
fn what_sets_the_item_up_goes_along() {
    let item =
        "export const take = memo(() => 7);\ntake.displayName = \"take\";\n\ntake.Item.size = 3;\n";
    let texts = moved(
        &[("a.js", &format!("{item}export const other = 1;\n"))],
        "take",
        "b.js",
    );
    assert_eq!(texts["b.js"], item);
    assert_eq!(texts["a.js"], "export const other = 1;\n");
    // Something else is between them.
    let a = "export function take() {}\nexport function Item() {}\n// Its parts.\ntake.Item = Item;\ntake.size = 1;\n";
    let texts = moved(&[("a.js", a)], "take", "b.js");
    assert_eq!(texts["a.js"], "export function Item() {}\n");
    assert_eq!(
        texts["b.js"],
        "import { Item } from \"./a.js\";\n\nexport function take() {}\n\n// Its parts.\ntake.Item = Item;\ntake.size = 1;\n"
    );
    // It shares its line.
    let a = "export const take = {};\nexport const other = 1; take.size = 1;\n";
    let moved = moves(&[("a.js", a)], "take", "b.js").unwrap();
    assert_eq!(
        moved.texts["a.js"],
        "import { take } from \"./b.js\";\n\nexport const other = 1; take.size = 1;\n"
    );
    assert!(
        moved.notes.contains(
            &"a.js still sets a part of `take`, and b.js alone does not have that (a.js:3:25)"
                .to_string()
        )
    );
}

#[test]
fn a_path_in_the_item_goes_by_its_new_folder() {
    let a = "export const take = async () => [\n  await import(\"./lib/deep.js\"),\n  new URL(\"./config.json\", import.meta.url),\n];\n";
    let files = [
        ("a.js", a),
        ("lib/deep.js", "export const deep = 1;\n"),
        ("config.json", "{}\n"),
    ];
    assert_eq!(
        moved(&files, "take", "lib/b.js")["lib/b.js"],
        a.replace("./lib/deep.js", "./deep.js")
            .replace("./config.json", "../config.json")
    );
}

/// The program stopped with "Cannot access 'take' before initialization".
#[test]
fn the_item_stands_in_front_of_the_code_that_uses_it() {
    let b = "import { take } from \"./a.js\";\n\nexport const c = 1;\n\n// All of them.\nexport const all = [take, c];\n";
    assert_eq!(
        gets("export const take = 7;\n", b),
        "export const c = 1;\n\nexport const take = 7;\n\n// All of them.\nexport const all = [take, c];\n"
    );
}

/// It stood above the constant that it needs, or between a decorator and its class.
#[test]
fn the_item_stands_behind_what_it_needs() {
    let a = "import { BASE } from \"./b.js\";\n\nexport const take = BASE * 2;\n";
    let b = "import { take } from \"./a.js\";\n\nexport const total = () => take;\n\nexport const BASE = 1;\n";
    assert_eq!(
        gets(a, b),
        "export const total = () => take;\n\nexport const BASE = 1;\n\nexport const take = BASE * 2;\n"
    );
    let b = "import { take } from \"./a.js\";\n\n// Of them.\n@dec(take)\nexport class B {}\n";
    assert_eq!(
        gets("export const take = 7;\n", b),
        "export const take = 7;\n\n// Of them.\n@dec(take)\nexport class B {}\n"
    );
}

/// "already declares `take`", and it was this very one.
#[test]
fn the_new_file_can_have_the_item_by_other_files() {
    let index = "export * from \"./a.js\";\n";
    let b = "import { take, other } from \"./index.js\";\n\nexport const b = () => take(other);\n";
    let files = [("a.js", A), ("index.js", index), ("b.js", b)];
    let texts = moved(&files, "take", "b.js");
    assert_eq!(
        texts["b.js"],
        "import { other } from \"./index.js\";\n\nexport const b = () => take(other);\n\nexport function take() {\n  return 7;\n}\n"
    );
    assert_eq!(
        texts["index.js"],
        "export * from \"./a.js\";\nexport { take } from \"./b.js\";\n"
    );
}

/// "is another one", and both are the same.
#[test]
fn a_package_can_be_imported_in_several_ways() {
    for (here, there) in [
        ("React from \"react\"", "* as React from \"react\""),
        ("React from \"node:react\"", "React from \"react\""),
        ("* as React from \"react\"", "React from \"react\""),
        ("React from \"node:fs\"", "* as React from \"fs\""),
    ] {
        let a = format!("import {here};\nexport const take = () => React.x;\n");
        let b = format!("import {there};\nexport const b = () => React.y;\n");
        assert_eq!(
            gets(&a, &b),
            format!("{b}\nexport const take = () => React.x;\n")
        );
    }
    // "api.get is not a function": the default of another package can be a thing of its own.
    let a = "import api from \"axios\";\nexport const take = () => api.get;\n";
    let b = "import * as api from \"axios\";\nexport const b = () => api.isError;\n";
    assert_eq!(
        broken(&[("a.js", a), ("b.js", b)], "take", "b.js"),
        ["`api` is another one in b.js than in a.js"]
    );
}

#[test]
fn an_import_of_a_type_becomes_one_of_the_value() {
    let a = "import { Bad } from \"./bad\";\nexport const take = () => new Bad();\n";
    let bad = ("bad.ts", "export class Bad {}\nexport class Worse {}\n");
    for (before, after) in [
        (
            "import type { Bad, Worse } from \"./bad\";\n\nexport const b = (a: Bad, c: Worse) => 1;\n",
            "import type { Worse } from \"./bad\";\nimport { Bad } from \"./bad\";\n\nexport const b = (a: Bad, c: Worse) => 1;\n",
        ),
        (
            "import { type Bad, Worse } from \"./bad\";\n\nexport const b = (a: Bad) => Worse;\n",
            "import { Worse, Bad } from \"./bad\";\n\nexport const b = (a: Bad) => Worse;\n",
        ),
    ] {
        let texts = moved(&[("a.ts", a), ("b.ts", before), bad], "take", "b.ts");
        assert_eq!(
            texts["b.ts"],
            format!("{after}\nexport const take = () => new Bad();\n")
        );
    }
}

#[test]
fn the_new_file_goes_on_showing_what_it_showed() {
    let a = "export default function take() {}\nexport const other = 1;\n";
    assert_eq!(
        gets(a, "export { default as take, other } from \"./a.js\";\n"),
        "export { other } from \"./a.js\";\nexport { take };\n\nexport default function take() {}\n"
    );
    assert_eq!(
        gets(A, "export { take as pull, take } from \"./a.js\";\n"),
        "export { take as pull };\n\nexport function take() {\n  return 7;\n}\n"
    );
}

#[test]
fn a_new_file_gets_the_directives() {
    let files = [(
        "a.tsx",
        "\"use client\";\n\nexport const take = 7;\nexport const x = 1;\n",
    )];
    let texts = moved(&files, "take", "b.tsx");
    assert_eq!(
        texts["b.tsx"],
        "\"use client\";\n\nexport const take = 7;\n"
    );
    assert_eq!(texts["a.tsx"], "\"use client\";\n\nexport const x = 1;\n");
}

#[test]
fn a_file_keeps_its_line_ends() {
    let texts = gets(A, "export const b = 2;\r\n");
    assert_eq!(
        texts,
        "export const b = 2;\r\n\r\nexport function take() {\r\n  return 7;\r\n}\r\n"
    );
}
