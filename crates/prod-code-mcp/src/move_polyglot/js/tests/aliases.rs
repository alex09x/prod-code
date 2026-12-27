/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! Imports that name a file by the settings of a project, or by the name of a package.

use super::*;

const PACKAGE: &str = "{ \"name\": \"app\", \"type\": \"module\", \"imports\": { \"#shop\": \"./src/a.js\", \"#lib/*\": \"./src/*.js\" } }\n";

/// `use` once `take` has gone from `src/a` to `src/b`, with the `settings` of the project.
fn follows(settings: (&str, &str), kind: &str, text: &str) -> String {
    let [a, b, user] = ["src/a", "src/b", "app/use"].map(|it| format!("{it}.{kind}"));
    let files = [(a.as_str(), A), (user.as_str(), text), settings];
    moved(&files, "take", &b)
        .remove(&user)
        .unwrap_or("-".to_string())
}

/// Nothing was said, and the program stopped with "does not provide an export named 'take'".
#[test]
fn an_alias_without_the_name_of_the_file_is_followed() {
    let settings = |paths: &str| format!("{{ \"compilerOptions\": {{ \"paths\": {paths} }} }}\n");
    let shop = settings("{ \"@shop\": [\"./src/a.ts\"] }");
    assert_eq!(
        follows(
            ("tsconfig.json", &shop),
            "ts",
            "import { take } from \"@shop\";\n"
        ),
        "import { take } from \"../src/b\";\n"
    );
    let package = ("package.json", PACKAGE);
    assert_eq!(
        follows(package, "js", "import { take } from \"#shop\";\n"),
        "import { take } from \"../src/b.js\";\n"
    );
    assert_eq!(
        follows(package, "js", "import { take } from \"#lib/a\";\n"),
        "import { take } from \"#lib/b\";\n"
    );
}

/// The settings with this name are made by a build, and git ignores them.
#[test]
fn the_library_of_a_kit_has_its_name() {
    let page = "<script>\n  import { take } from \"$lib/a\";\n  take();\n</script>\n";
    let files = [
        ("src/lib/a.js", A),
        ("svelte.config.js", "export default {};\n"),
        (
            "package.json",
            "{ \"name\": \"app\", \"type\": \"module\" }\n",
        ),
        ("src/routes/+page.svelte", page),
    ];
    let page = page.replace("$lib/a", "$lib/b");
    let texts = moved(&files, "take", "src/lib/b.js");
    assert_eq!(texts["src/routes/+page.svelte"], page);
}

#[test]
fn an_alias_for_a_library_goes_on_showing_the_item() {
    for (paths, module) in [
        ("{ \"@x/ui\": [\"./libs/ui/src/index.ts\"] }", "@x/ui"),
        ("{ \"@x/*\": [\"./libs/*/src\"] }", "@x/ui"),
    ] {
        let settings = format!("{{ \"compilerOptions\": {{ \"paths\": {paths} }} }}\n");
        let user = format!("import {{ take }} from \"{module}\";\n");
        let files = [
            ("libs/ui/src/index.ts", A),
            ("tsconfig.json", settings.as_str()),
            ("app/use.ts", user.as_str()),
        ];
        let texts = moved(&files, "take", "libs/ui/src/b.ts");
        assert_eq!(texts.len(), 2, "{texts:?}");
        assert!(texts["libs/ui/src/index.ts"].starts_with("export { take } from \"./b\";\n"));
    }
}

#[test]
fn the_settings_of_a_project_can_be_in_several_files() {
    let paths = "{ \"compilerOptions\": { \"paths\": { \"@/*\": [\"./src/*\"] } } }\n";
    for settings in [
        "{ \"files\": [], \"references\": [{ \"path\": \"./tsconfig.app.json\" }] }\n",
        "{ \"extends\": \"./tsconfig.app\", \"compilerOptions\": { \"baseUrl\": \".\" } }\n",
        "{ \"extends\": [\"./gone.json\", \"./tsconfig.app.json\"] }\n",
    ] {
        let files = [
            ("src/a.ts", A),
            ("tsconfig.json", settings),
            ("tsconfig.app.json", paths),
            ("src/use.ts", "import { take } from \"@/a\";\n"),
        ];
        assert_eq!(
            moved(&files, "take", "src/b.ts")["src/use.ts"],
            "import { take } from \"@/b\";\n",
            "{settings}"
        );
    }
}

/// The compiler refused the import: "Did you mean './b.js'?"
#[test]
fn an_import_has_an_ending_where_the_settings_want_one() {
    let a = "export function take() {}\nexport const other = take;\n";
    let path = |settings: &str, package: &str| {
        let files = [
            ("a.ts", a),
            ("tsconfig.json", settings),
            ("package.json", package),
        ];
        let text = moved(&files, "take", "b.ts").remove("a.ts").unwrap();
        text.split('"').nth(1).unwrap().to_string()
    };
    let options = |it: &str| format!("{{ \"compilerOptions\": {{ {it} }} }}\n");
    // Node runs the sources, and has no `b.js`.
    let own = "\"module\": \"NodeNext\", \"noEmit\": true, \"allowImportingTsExtensions\": true";
    assert_eq!(path(&options(own), "{}\n"), "./b.ts");
    let bundler = options("\"module\": \"esnext\", \"moduleResolution\": \"bundler\"");
    assert_eq!(path(&options("\"module\": \"NodeNext\""), "{}\n"), "./b.js");
    assert_eq!(path(&bundler, "{ \"type\": \"module\" }\n"), "./b");
    // Node runs what the compiler writes.
    let written = options("\"module\": \"esnext\", \"outDir\": \"dist\"");
    assert_eq!(path(&written, "{ \"type\": \"module\" }\n"), "./b.js");
    assert_eq!(path(&written, "{}\n"), "./b");
}

/// The path led out of the package, and the program did not start.
#[test]
fn another_package_has_the_item_by_its_name() {
    let shared = ("shared/package.json", "{ \"name\": \"@x/shared\" }\n");
    let index = ("shared/src/index.ts", "export * from \"./c.js\";\n");
    let used = |app: &str| {
        let files = [
            ("app/src/a.ts", A),
            ("app/src/use.ts", "import { take } from \"./a.js\";\n"),
            ("app/package.json", app),
            ("shared/src/c.ts", "export const c = 1;\n"),
            shared,
            index,
        ];
        moves(&files, "take", "shared/src/b.ts").unwrap()
    };
    let depends = "{ \"name\": \"app\", \"dependencies\": { \"@x/shared\": \"*\" } }\n";
    let moved = used(depends);
    assert_eq!(moved.problems, Vec::<String>::new());
    assert_eq!(
        moved.texts["app/src/use.ts"],
        "import { take } from \"@x/shared\";\n"
    );
    assert_eq!(
        moved.texts["shared/src/index.ts"],
        "export * from \"./c.js\";\nexport { take } from \"./b.js\";\n"
    );
    assert_eq!(
        used("{ \"name\": \"app\" }\n").problems,
        ["the package around it does not depend on `@x/shared` (app/src/use.ts:1:1)"]
    );
}

#[test]
fn a_part_of_a_package_that_others_import_is_told() {
    let package = "{ \"name\": \"shop\", \"exports\": { \".\": \"./index.js\", \"./a\": \"./src/a.js\", \"./of/*\": \"./dist/of/*.js\" } }\n";
    let notes = |old: &str| {
        let files = [(old, A), ("package.json", package), ("index.js", "")];
        let mut notes = moves(&files, "take", "src/b.js").unwrap().notes;
        notes.retain(|it| it.contains("shows to others"));
        notes
    };
    assert_eq!(
        notes("src/a.js"),
        ["src/a.js is what `shop/a` shows to others, and no longer exports `take`"]
    );
    assert_eq!(
        notes("src/of/c.js"),
        ["src/of/c.js is what `shop/of/c` shows to others, and no longer exports `take`"]
    );
    assert_eq!(notes("src/d.js"), Vec::<String>::new());
}

#[test]
fn a_file_with_the_name_of_a_package_is_another_thing() {
    let files = [
        (
            "src/a.js",
            "import { format } from \"date-fns\";\nexport const take = format(1);\n",
        ),
        (
            "src/date-fns.js",
            "import { format } from \"date-fns\";\nexport { format };\n",
        ),
        (
            "jsconfig.json",
            "{ \"compilerOptions\": { \"baseUrl\": \"src\" } }\n",
        ),
        (
            "package.json",
            "{ \"name\": \"app\", \"dependencies\": { \"date-fns\": \"4\" } }\n",
        ),
    ];
    assert_eq!(
        moved(&files, "take", "src/b.js")["src/b.js"],
        "import { format } from \"date-fns\";\n\nexport const take = format(1);\n"
    );
    // Names that lead to each other lead nowhere, and end nobody's search.
    let circle = |other: &str| format!("import {{ x }} from \"./{other}.js\";\nexport {{ x }};\n");
    let (one, two) = (circle("two"), circle("one"));
    let a = "import { x } from \"./one.js\";\nexport const take = x;\n";
    let files = [("a.js", a), ("one.js", &one), ("two.js", &two)];
    assert!(moves(&files, "take", "b.js").is_ok());
}

/// The types beside a script were taken for the script.
#[test]
fn a_script_comes_before_its_types() {
    let user = "import { take } from \"./a\";\n";
    let types = "export function take(): number;\nexport function other(): number;\n";
    let files = [("a.js", A), ("a.d.ts", types), ("use.js", user)];
    let moved = moves(&files, "take", "b.js").unwrap();
    assert_eq!(moved.texts["use.js"], "import { take } from \"./b\";\n");
    assert_eq!(
        moved.problems,
        ["it describes a.js and still has `take` (a.d.ts)"]
    );
}
