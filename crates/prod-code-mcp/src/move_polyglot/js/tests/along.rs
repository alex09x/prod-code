/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! What goes along with an item besides its own lines.

use super::*;

/// The new `b` once `take` has come from `a`, which is in another folder.
fn deep(a: &str) -> Moved {
    let files = [
        ("src/a.ts", a),
        ("src/pages/x.ts", "export const x = 1;\n"),
        ("src/x.html", "\n"),
    ];
    moves(&files, "take", "src/lib/b.ts").unwrap()
}

/// The pages were gone, and nothing told so.
#[test]
fn every_path_goes_by_the_new_folder() {
    for (code, moved) in [
        (
            "import.meta.glob(\"./pages/*.ts\")",
            "import.meta.glob(\"../pages/*.ts\")",
        ),
        (
            "import.meta.glob([\"./pages/*.ts\", \"!./pages/x.ts\"])",
            "import.meta.glob([\"../pages/*.ts\", \"!../pages/x.ts\"])",
        ),
        (
            "(it: string) => import(`./pages/${it}.ts`)",
            "(it: string) => import(`../pages/${it}.ts`)",
        ),
        (
            "(it: string) => import(`./${it}.ts`)",
            "(it: string) => import(`../${it}.ts`)",
        ),
        (
            "import.meta.resolve(\"./pages/x.ts\")",
            "import.meta.resolve(\"../pages/x.ts\")",
        ),
        (
            "(it: import(\"./pages/x\").X) => it",
            "(it: import(\"../pages/x\").X) => it",
        ),
        ("import(\"node:fs\")", "import(\"node:fs\")"),
    ] {
        let made = deep(&format!("export const take = {code};\n"));
        assert_eq!(made.problems, Vec::<String>::new(), "{code}");
        assert_eq!(
            made.texts["src/lib/b.ts"],
            format!("export const take = {moved};\n")
        );
    }
    let view = "@Component({ templateUrl: \"./x.html\" })\nexport class take {}\n";
    assert_eq!(
        deep(view).texts["src/lib/b.ts"],
        view.replace("./x.html", "../x.html")
    );
}

/// The program looked for its files in the new folder.
#[test]
fn an_item_that_asks_for_its_place_stays_in_the_folder() {
    for what in ["__dirname", "import.meta.dirname", "import.meta.url"] {
        let a = format!("export const take = () => join({what}, \"views\");\n");
        assert_eq!(
            deep(&a).problems,
            [format!(
                "the item asks for the place of its file by `{what}`, and it goes to another folder \
                 (src/a.ts:1:32)"
            )]
        );
        assert_eq!(moved(&[("a.ts", &a)], "take", "b.ts").len(), 2);
    }
    let own = "export const take = (__dirname: string) => __dirname + import.meta.env.X;\n";
    assert_eq!(deep(own).problems, Vec::<String>::new());
}

/// A package is found from every folder, and a relative path is changed.
#[test]
fn what_loads_packages_can_go_to_another_folder() {
    for (code, moved) in [
        ("createRequire(import.meta.url)(\"x/package.json\")", None),
        (
            "() => {\n  const require = createRequire(import.meta.url);\n  return require(\"./x.json\");\n}",
            Some(("./x.json", "../x.json")),
        ),
    ] {
        let import = "import { createRequire } from \"node:module\";\n";
        let a = format!("{import}\nexport const take = {code};\n");
        let made = deep(&a);
        assert_eq!(made.problems, Vec::<String>::new(), "{code}");
        let (from, to) = moved.unwrap_or_default();
        assert_eq!(made.texts["src/lib/b.ts"], a.replace(from, to));
    }
    for code in [
        "createRequire(import.meta.url)(\"./x.json\")",
        "() => {\n  const load = createRequire(import.meta.url);\n  return load(\"./x.json\");\n}",
    ] {
        let told = deep(&format!("export const take = {code};\n")).problems;
        assert!(
            told[0].starts_with("the item asks for the place"),
            "{told:?}"
        );
    }
    // That of the old file goes on looking from there.
    let a = "import { createRequire } from \"node:module\";\n\nconst require = createRequire(import.meta.url);\nexport const take = () => require(\"./x.json\");\nexport const other = require(\"./x.json\");\n";
    assert_eq!(
        deep(a).texts["src/lib/b.ts"],
        "import { require } from \"../a\";\n\nexport const take = () => require(\"./x.json\");\n"
    );
}

/// The comment stayed behind, and stood above the next function.
#[test]
fn the_comment_on_the_first_function_goes_along() {
    let rest = "export const other = 1;\n";
    for (above, stays) in [
        (
            "// Rounds as the tax office wants it.\n// See the rules.\n",
            "",
        ),
        ("// Of money.\n\n// Rounds.\n", "// Of money.\n\n"),
        ("/** Rounds. */\n", ""),
    ] {
        let a = format!("{above}export function take() {{}}\n\n{rest}");
        let texts = moved(&[("a.js", &a)], "take", "b.js");
        assert_eq!(texts["a.js"], format!("{stays}{rest}"));
        let along = &above[stays.len()..];
        assert_eq!(
            texts["b.js"],
            format!("{along}export function take() {{}}\n")
        );
    }
}

#[test]
fn a_comment_for_a_tool_goes_with_its_import() {
    let tool = "// eslint-disable-next-line import/no-unresolved\n";
    let a = format!(
        "import {{ names }} from \"./names.js\";\n{tool}import legacy from \"./fill.js\";\nimport {{ more }} from \"./names.js\";\n\nexport const take = () => legacy;\nexport const other = [names, more];\n"
    );
    let files = [
        ("a.js", a.as_str()),
        ("fill.js", "export default 1;\n"),
        (
            "names.js",
            "export const names = 1;\nexport const more = 2;\n",
        ),
    ];
    let texts = moved(&files, "take", "b.js");
    assert_eq!(
        texts["a.js"],
        "import { names } from \"./names.js\";\nimport { more } from \"./names.js\";\n\nexport const other = [names, more];\n"
    );
    assert_eq!(
        texts["b.js"],
        format!("{tool}import legacy from \"./fill.js\";\n\nexport const take = () => legacy;\n")
    );
}

/// The styles were gone from the page.
#[test]
fn an_import_for_its_effect_goes_with_the_last_item() {
    let a = "import \"./App.css\";\nimport { x } from \"./x.js\";\n\nexport default function take() {\n  return x;\n}\n";
    let files = [
        ("src/App.jsx", a),
        ("src/x.js", "export const x = 1;\n"),
        ("src/App.css", ""),
        ("src/main.jsx", "import App from \"./App.jsx\";\nApp();\n"),
    ];
    let texts = moved(&files, "take", "src/pages/App.jsx");
    assert_eq!(texts["src/App.jsx"], "");
    assert_eq!(
        texts["src/pages/App.jsx"],
        "import { x } from \"../x.js\";\nimport \"../App.css\";\n\nexport default function take() {\n  return x;\n}\n"
    );
    // Something else stays there.
    let more = format!("{a}export const other = 1;\n");
    let mut files = files;
    files[0].1 = &more;
    let moved = moves(&files, "take", "src/pages/App.jsx").unwrap();
    assert!(moved.notes.contains(
        &"src/main.jsx no longer loads src/App.jsx, which imports `./App.css` for what that does \
          (src/App.jsx:1:1)"
            .to_string()
    ));
}

#[test]
fn the_words_for_markup_hold_for_the_item_too() {
    let word = "/** @jsxImportSource @emotion/react */\n";
    let a = format!(
        "{word}\nexport const take = () => <p css={{1}} />;\nexport const other = () => <i />;\n"
    );
    let texts = moved(&[("a.jsx", &a)], "take", "b.jsx");
    assert_eq!(
        texts["b.jsx"],
        format!("{word}\nexport const take = () => <p css={{1}} />;\n")
    );
    let b = "export const b = () => <b />;\n";
    assert_eq!(
        broken(&[("a.jsx", &a), ("b.jsx", b)], "take", "b.jsx"),
        [
            "a.jsx and b.jsx do not make the same of markup: `/** @jsxImportSource @emotion/react */`"
        ]
    );
    let plain = "export const take = 1;\nexport const other = () => <i />;\n";
    let a = format!("{word}\n{plain}");
    assert_eq!(
        moved(&[("a.jsx", &a)], "take", "b.jsx")["b.jsx"],
        "export const take = 1;\n"
    );
}

#[test]
fn a_component_that_leaves_the_client_is_told() {
    let client = "\"use client\";\n\nexport function take() {}\nexport const other = 1;\n";
    let b = "export const b = 1;\n";
    let moved = moves(&[("a.jsx", client), ("b.jsx", b)], "take", "b.jsx").unwrap();
    assert_eq!(
        moved.notes[0],
        "a.jsx has \"use client\", and b.jsx does not"
    );
    let server = client.replace("client", "server");
    assert_eq!(
        broken(&[("a.js", &server), ("b.js", b)], "take", "b.js"),
        ["`take` can be called from outside, and in b.js it could not: that has no \"use server\""]
    );
}

/// `new Image()` made a component of the new file.
#[test]
fn a_name_of_the_browser_can_be_another_thing_there() {
    let a = "export const take = () => new Image();\n";
    let b = "import { Image } from \"./ui.js\";\nexport const b = () => Image();\n";
    let ui = ("ui.js", "export const Image = () => 1;\n");
    assert_eq!(
        broken(&[("a.js", a), ("b.js", b), ui], "take", "b.js"),
        ["`Image` is another one in b.js than in a.js"]
    );
    let own = "export function Image() {}\n";
    assert_eq!(
        broken(&[("a.js", own), ("b.js", a)], "Image", "b.js"),
        ["b.js uses another `Image`, which no file declares"]
    );
    let own = "export const structuredClone = (it) => it;\n";
    let b = "export const b = (it) => structuredClone(it);\n";
    assert_eq!(
        broken(&[("a.js", own), ("b.js", b)], "structuredClone", "b.js"),
        ["b.js uses another `structuredClone`, which no file declares"]
    );
    // It comes along with the item, and covers that of the file.
    let a = "import { Map } from \"./ui.js\";\nexport const take = () => Map();\n";
    let b = "export const b = () => new Map();\n";
    let ui = ("ui.js", "export const Map = () => 1;\n");
    assert_eq!(
        broken(&[("a.js", a), ("b.js", b), ui], "take", "b.js"),
        ["b.js uses another `Map`, which no file declares"]
    );
    // A `.d.ts` tells the compiler of it.
    let a = "export const take = () => VERSION;\n";
    let b = "const VERSION = 1;\nexport const b = VERSION;\n";
    let types = ("globals.d.ts", "declare const VERSION: string;\n");
    assert_eq!(
        broken(&[("a.ts", a), ("b.ts", b), types], "take", "b.ts"),
        ["`VERSION` is another one in b.ts than in a.ts"]
    );
    // Node has modules with the same things.
    for (import, used) in [
        ("import process from \"node:process\";", "process.env"),
        ("import { URL } from \"url\";", "new URL(\"x:y\")"),
        (
            "import { performance } from \"node:perf_hooks\";",
            "performance.now()",
        ),
    ] {
        let a = format!("export const take = () => {used};\n");
        let b = format!("{import}\nexport const b = () => {used};\n");
        assert_eq!(
            moved(&[("a.js", &a), ("b.js", &b)], "take", "b.js").len(),
            2
        );
        let (a, b) = (
            format!("{import}\n{a}"),
            format!("export const b = () => {used};\n"),
        );
        assert_eq!(
            moved(&[("a.js", &a), ("b.js", &b)], "take", "b.js").len(),
            2
        );
    }
    let a = "export const take = () => setTimeout(1);\n";
    let b = "import { setTimeout } from \"node:timers/promises\";\nexport const b = setTimeout;\n";
    assert_eq!(
        broken(&[("a.js", a), ("b.js", b)], "take", "b.js"),
        ["`setTimeout` is another one in b.js than in a.js"]
    );
    // Somebody has written the use first.
    let used = "export const b = () => take();\n";
    assert_eq!(
        moved(&[("a.js", A), ("b.js", used)], "take", "b.js").len(),
        2
    );
}

#[test]
fn a_new_file_ends_its_lines_as_the_old_one() {
    let a = "\"use client\";\r\nimport { x } from \"./x.js\";\r\n\r\nexport const take = x;\r\nexport const other = 1;\r\n";
    let files = [("a.js", a), ("x.js", "export const x = 1;\r\n")];
    assert_eq!(
        moved(&files, "take", "b.js")["b.js"],
        "\"use client\";\r\n\r\nimport { x } from \"./x.js\";\r\n\r\nexport const take = x;\r\n"
    );
}

/// The compiler refused these, or the file without its comments.
#[test]
fn the_types_in_comments_count_where_a_compiler_reads_them() {
    let a = "import { Cart } from \"./cart.js\";\n\n/** @param {import(\"./cart.js\").Cart} it */\nexport const take = (it) => new Cart(it);\n\n/** @param {Cart} it */\nexport const other = (it) => it;\n";
    let cart = ("src/cart.js", "export class Cart {}\n");
    let texts = moved(&[("src/a.js", a), cart], "take", "src/lib/b.js");
    assert_eq!(
        texts["src/a.js"],
        "import { Cart } from \"./cart.js\";\n\n/** @param {Cart} it */\nexport const other = (it) => it;\n"
    );
    assert_eq!(
        texts["src/lib/b.js"],
        "import { Cart } from \"../cart.js\";\n\n/** @param {import(\"../cart.js\").Cart} it */\nexport const take = (it) => new Cart(it);\n"
    );
    let a = "export class take {}\n\n/** @param {take} it */\nexport const other = (it) => it;\n";
    let rest = &a["export class take {}\n\n".len()..];
    assert_eq!(moved(&[("a.js", a)], "take", "b.js")["a.js"], rest);
    let checked = (
        "jsconfig.json",
        "{ \"compilerOptions\": { \"checkJs\": true } }\n",
    );
    assert_eq!(
        moved(&[("a.js", a), checked], "take", "b.js")["a.js"],
        format!("import {{ take }} from \"./b.js\";\n\n{rest}")
    );
}

/// `./hello.txt?raw` "leads to no file".
#[test]
fn a_file_that_a_bundler_reads_goes_along() {
    let a = "import text from \"./hello.txt?raw\";\nimport code from \"./x.js?raw\";\nimport Logo from \"./logo.svg?react\";\nimport made from \"./made/queries\";\n\nexport const take = [text, code, Logo, made];\n";
    let files = [
        ("src/a.js", a),
        ("src/x.js", "export const x = 1;\n"),
        ("src/hello.txt", ""),
        (".gitignore", "made\n"),
        ("src/made/queries.js", "export default 1;\n"),
    ];
    assert_eq!(
        moved(&files, "take", "src/lib/b.js")["src/lib/b.js"],
        a.replace("./", "../")
    );
    assert_eq!(moved(&files, "take", "src/b.js")["src/b.js"], a);
}

#[test]
fn a_value_that_is_made_early_is_told() {
    let a = "import dotenv from \"dotenv\";\n\ndotenv.config();\n\nexport const take = Number(process.env.PORT);\nexport const other = 1;\n";
    let notes = moves(&[("a.js", a)], "take", "b.js").unwrap().notes;
    assert!(
        notes[0].starts_with("`take` got its value behind the code at line 3 of the old file."),
        "{notes:?}"
    );
    let a = a.replace("Number(process.env.PORT)", "3000");
    assert_eq!(
        moves(&[("a.js", &a)], "take", "b.js").unwrap().notes,
        Vec::<String>::new()
    );
}
