/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What an item uses of the file that it leaves.

use super::*;

/// The old file `a` and the new one once `take` has gone from there.
fn goes(a: &str, b: &str) -> (String, String) {
    let is_typed = a.contains(": ");
    let (old, new) = if is_typed {
        ("a.ts", "b.ts")
    } else {
        ("a.js", "b.js")
    };
    let mut texts = moved(&[(old, a), (new, b)], "take", new);
    let old = texts.remove(old).unwrap_or_default();
    (old, texts.remove(new).unwrap_or_default())
}

#[test]
fn the_old_file_shows_what_the_item_uses() {
    let other = "export const other = () => LIMIT;\n";
    assert_eq!(
        goes(
            &format!("// The most.\nconst LIMIT = 3;\n\nexport const take = () => LIMIT;\n{other}"),
            ""
        ),
        (
            format!("// The most.\nexport const LIMIT = 3;\n\n{other}"),
            "import { LIMIT } from \"./a.js\";\n\nexport const take = () => LIMIT;\n".to_string()
        )
    );
    // It is there already, under one name or another.
    for (list, wanted) in [
        ("export { LIMIT };\n", "{ LIMIT }"),
        ("export { LIMIT as MAX };\n", "{ MAX as LIMIT }"),
        ("export { LIMIT as MAX, LIMIT };\n", "{ LIMIT }"),
    ] {
        let a = format!("const LIMIT = 3;\n{other}{list}");
        assert_eq!(
            goes(&format!("export const take = () => LIMIT;\n{a}"), ""),
            (
                a,
                format!("import {wanted} from \"./a.js\";\n\nexport const take = () => LIMIT;\n")
            )
        );
    }
    let class = "export default class Shop {}\n";
    assert_eq!(
        goes(
            &format!("{class}export const take = () => new Shop();\n"),
            ""
        ),
        (
            class.to_string(),
            "import Shop from \"./a.js\";\n\nexport const take = () => new Shop();\n".to_string()
        )
    );
}

#[test]
fn an_export_is_written_as_the_others_of_the_file_are() {
    let take = "function take() {\n  return LIMIT;\n}\n";
    for (before, after) in [
        (
            "const LIMIT = 3;\nconst other = LIMIT;\nexport { other };\n",
            "const LIMIT = 3;\nconst other = LIMIT;\nexport { other, LIMIT };\n",
        ),
        (
            "const LIMIT = 3;\nconst other = LIMIT;\nexport { take };\n",
            "export const LIMIT = 3;\nconst other = LIMIT;\n",
        ),
        // It is not declared alone.
        (
            "const LIMIT = 3, more = 4;\nexport const other = LIMIT + more;\n",
            "const LIMIT = 3, more = 4;\nexport const other = LIMIT + more;\n\nexport { LIMIT };\n",
        ),
        (
            "var LIMIT = 3;\nvar LIMIT = 4;\n",
            "var LIMIT = 3;\nvar LIMIT = 4;\n\nexport { LIMIT };\n",
        ),
        (
            "async function LIMIT() {}\n",
            "export async function LIMIT() {}\n",
        ),
        ("@dec\nclass LIMIT {}\n", "@dec\nexport class LIMIT {}\n"),
    ] {
        assert_eq!(goes(&format!("{before}{take}"), "").0, after, "{before}");
    }
    let overloads = "function LIMIT(a: string): void;\nfunction LIMIT(a: any) {}\n";
    assert_eq!(
        goes(&format!("{overloads}{take}"), "").0,
        "export function LIMIT(a: string): void;\nexport function LIMIT(a: any) {}\n"
    );
}

#[test]
fn a_type_comes_as_one() {
    let a = "interface Shape { size: number }\nclass Shop {}\nclass Item {}\n\nexport function take(shape: Shape, shop: Shop): Item {\n  return new Item();\n}\n";
    let (old, new) = goes(a, "");
    assert_eq!(
        old,
        "export interface Shape { size: number }\nexport class Shop {}\nexport class Item {}\n"
    );
    assert!(
        new.starts_with(
            "import { Item } from \"./a\";\nimport type { Shape, Shop } from \"./a\";\n\nexport function take("
        ),
        "{new}"
    );
    // A list of values has no types in it for every compiler.
    let a = "interface Shape { size: number }\nconst other = 1;\nconst take = (a: Shape) => a;\nexport { other };\n";
    assert_eq!(
        goes(a, "").0,
        "export interface Shape { size: number }\nconst other = 1;\nexport { other };\n"
    );
    // The type of a parameter is a value there, for those who make the object.
    let a = "class Shop {}\n\n@Injectable()\nexport class take {\n  constructor(private shop: Shop) {}\n}\n";
    assert!(goes(a, "").1.starts_with("import { Shop } from \"./a\";\n"));
}

#[test]
fn an_import_of_the_old_file_gets_the_name_too() {
    let a = "const LIMIT = 3;\nexport const other = LIMIT;\nexport const take = () => LIMIT;\n";
    let b = "import { other, take } from \"./a.js\";\nexport const b = () => take(other);\n";
    assert_eq!(
        goes(a, b).1,
        "import { other, LIMIT } from \"./a.js\";\nexport const b = () => take(other);\n\nexport const take = () => LIMIT;\n"
    );
    // It has it already.
    let a = a.replace("const LIMIT", "export const LIMIT");
    let b = "import { LIMIT } from \"./a.js\";\nexport const b = LIMIT;\n";
    let after = "import { LIMIT } from \"./a.js\";\nexport const b = LIMIT;\n\nexport const take = () => LIMIT;\n";
    assert_eq!(goes(&a, b).1, after);
}

/// The import had nothing to import at run time.
#[test]
fn what_only_tells_the_compiler_goes_along_as_a_copy() {
    let take = "export const take = (): string => VERSION;\n";
    let version = "declare const VERSION: string;\n";
    let other = "export const other = VERSION;\n";
    assert_eq!(
        goes(&format!("{version}\n{take}"), ""),
        (String::new(), format!("{version}\n{take}"))
    );
    assert_eq!(
        goes(&format!("{version}\n{take}{other}"), ""),
        (format!("{version}\n{other}"), format!("{version}\n{take}"))
    );
    let b = format!("{version}export const b = VERSION;\n");
    assert_eq!(
        goes(&format!("{version}{take}"), &b).1,
        format!("{b}\n{take}")
    );
}

#[test]
fn a_name_that_cannot_be_shown_is_told() {
    let a = "const LIMIT = 3;\nexport const take = () => LIMIT;\nexport const other = LIMIT;\n";
    let star = format!("export * from \"./more.js\";\n{a}");
    let more = ("more.js", "export const LIMIT = 9;\n");
    assert_eq!(
        broken(&[("a.js", &star), more], "take", "b.js")[0],
        "the item uses `LIMIT` of a.js, which exports another `LIMIT`"
    );
    // Those who have `LIMIT` from the index would get none.
    let files = [
        ("a.js", a),
        more,
        (
            "index.js",
            "export * from \"./a.js\";\nexport * from \"./more.js\";\n",
        ),
    ];
    assert_eq!(
        broken(&files, "take", "b.js"),
        [
            "two of its `export *` bring another `LIMIT` each now, so that it exports none (index.js)"
        ]
    );
    let server = format!("\"use server\";\n{a}");
    assert_eq!(
        broken(&[("a.js", &server)], "take", "b.js")[0],
        "the item uses `LIMIT` of a.js, which can export nothing for it: it has \"use server\", and \
         others can call from outside all that it exports. Move `LIMIT` first"
    );
    let next = (
        "package.json",
        "{ \"dependencies\": { \"next\": \"16\" } }\n",
    );
    let route = [("src/app/page.tsx", a), next];
    assert_eq!(
        broken(&route, "take", "src/b.tsx")[0],
        "the item uses `LIMIT` of src/app/page.tsx, which can export nothing for it: it is a route of \
         Next.js. Move `LIMIT` first"
    );
    assert_eq!(moved(&route[..1], "take", "src/b.tsx").len(), 2);
    let kit = [("src/+page.js", a)];
    assert!(broken(&kit, "take", "src/b.js")[0].contains("a route of SvelteKit"));
    let packages = [
        ("shop/a.ts", a),
        ("shop/package.json", "{ \"name\": \"shop\" }\n"),
        ("app/package.json", "{ \"name\": \"app\" }\n"),
    ];
    assert_eq!(
        broken(&packages, "take", "app/b.ts")[0],
        "the item uses `LIMIT` of shop/a.ts, which is in another package. Move `LIMIT` first"
    );
}

#[test]
fn a_file_with_routes_or_actions_gets_no_other_exports() {
    let a = "export const take = () => 7;\nexport const other = 1;\n";
    let server = "\"use server\";\nexport async function b() {}\n";
    assert_eq!(
        broken(&[("a.js", a), ("b.js", server)], "take", "b.js"),
        [
            "b.js can have no more exports: it has \"use server\", and others can call from outside \
             all that it exports"
        ]
    );
    // It was an action before, or it was none and becomes none.
    let actions = "\"use server\";\nexport async function take() {}\nasync function other() {}\n";
    let texts = moved(&[("a.js", actions), ("b.js", server)], "take", "b.js");
    assert_eq!(texts.len(), 2);
    let texts = moved(&[("a.js", actions)], "take", "b.js");
    assert!(texts["b.js"].starts_with("\"use server\";\n"));
    let texts = moved(&[("a.js", actions)], "other", "b.js");
    assert_eq!(texts["b.js"], "export async function other() {}\n");
}

/// `b.js` loads `a.js` now, and `a.js` has loaded `b.js` before.
#[test]
fn what_the_item_needs_while_it_loads_has_to_be_there() {
    let a = "const LIMIT = 3;\nexport const take = LIMIT * 2;\n";
    let late = "b.js needs `LIMIT` of a.js while it loads, and a.js loads b.js first (b.js:3:21)";
    let used = format!("{a}export const other = () => take;\n");
    assert_eq!(broken(&[("a.js", &used)], "take", "b.js"), [late]);
    assert_eq!(goes(a, "").0, "export const LIMIT = 3;\n");
    // A function can wait, and so can one that uses a function.
    let a =
        "const LIMIT = 3;\nexport const take = () => LIMIT;\nexport const other = () => take;\n";
    assert_eq!(
        goes(a, "").0,
        "import { take } from \"./b.js\";\n\nexport const LIMIT = 3;\nexport const other = () => take;\n"
    );
}

#[test]
fn a_file_that_does_something_while_it_loads_is_told() {
    let notes = |a: &str, b: &str| {
        let files = [("a.js", a), ("b.js", b), ("use.js", "import \"./b.js\";\n")];
        let mut notes = moves(&files, "take", "b.js").unwrap().notes;
        notes.retain(|it| it.contains("while it loads"));
        notes
    };
    let a = "const LIMIT = 3;\nexport const take = () => LIMIT;\n";
    let b = "export const b = 2;\n";
    for (code, place) in [
        ("main();\n", "2:1"),
        ("await main();\n", "2:1"),
        ("window.shop = 1;\n", "2:1"),
        ("if (LIMIT) main();\n", "2:12"),
        ("try { main(); } catch {}\n", "2:7"),
        ("for (const it of LIMIT) it.run();\n", "2:25"),
        ("if (import.meta.main) main();\n", ""),
        ("take.displayName = \"take\";\n", ""),
        ("Object.freeze(LIMIT);\n", ""),
        ("LIMIT;\n", ""),
    ] {
        let told = notes(&format!("{a}{code}"), b);
        let expected = format!(
            "b.js and use.js load a.js now, which does something while it loads (a.js:{place})"
        );
        let expected = (!place.is_empty()).then_some(expected);
        let expected: Vec<String> = expected.into_iter().collect();
        assert_eq!(told, expected, "{code}");
    }
    // The other way round, for those who get the item from there.
    let a = "export const take = 1;\nexport const other = () => take;\n";
    assert_eq!(
        notes(a, "listen(80);\n"),
        ["a.js loads b.js now, which does something while it loads (b.js:1:1)"]
    );
}
