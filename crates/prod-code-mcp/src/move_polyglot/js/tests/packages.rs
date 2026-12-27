/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Packages of one checkout that import each other by their names.

use super::*;

const SHOP: &str = "{ \"name\": \"@x/shop\", \"private\": true, \"main\": \"dist/index.js\" }\n";

/// "Cannot find package 'my-app'": the folder around the package has a name too.
#[test]
fn a_folder_beside_a_package_goes_by_its_path() {
    let named = |name: &str| format!("{{ \"name\": \"{name}\", \"type\": \"module\" }}\n");
    let (app, functions) = (named("my-app"), named("functions"));
    let user = "import { take } from \"./a.js\";\n";
    let files = [
        ("functions/src/a.js", A),
        ("functions/src/use.js", user),
        ("functions/package.json", functions.as_str()),
        ("package.json", app.as_str()),
        ("shared/b.js", "export const b = 1;\n"),
    ];
    assert_eq!(
        moved(&files, "take", "shared/b.js")["functions/src/use.js"],
        "import { take } from \"../../shared/b.js\";\n"
    );
    // The other way round: scripts of the checkout use the sources of a package.
    let files = [
        ("scripts/a.js", A),
        ("scripts/use.js", user),
        ("package.json", app.as_str()),
        ("lib/package.json", functions.as_str()),
        ("lib/src/b.js", "export const b = 1;\n"),
    ];
    assert_eq!(
        moved(&files, "take", "lib/src/b.js")["scripts/use.js"],
        "import { take } from \"../lib/src/b.js\";\n"
    );
    let depends = "{ \"name\": \"my-app\", \"dependencies\": { \"functions\": \"*\" } }\n";
    let index = ("lib/index.js", "export * from \"./src/b.js\";\n");
    let files = [
        files[0],
        files[1],
        ("package.json", depends),
        files[3],
        files[4],
        index,
    ];
    assert_eq!(
        moved(&files, "take", "lib/src/b.js")["scripts/use.js"],
        "import { take } from \"functions\";\n"
    );
}

/// Nobody was told that the others lost the item.
#[test]
fn a_package_goes_on_showing_the_item() {
    let files = [
        ("shop/src/index.ts", A),
        ("shop/package.json", SHOP),
        ("shop/src/use.ts", "import { take } from \"./index\";\n"),
        ("app/use.ts", "import { take } from \"@x/shop\";\n"),
        (
            "app/whole.ts",
            "import * as shop from \"@x/shop\";\nshop.take();\n",
        ),
    ];
    let texts = moved(&files, "take", "shop/src/b.ts");
    assert_eq!(
        texts["shop/src/index.ts"],
        "export { take } from \"./b\";\n\nexport function other() {\n  return 1;\n}\n"
    );
    assert_eq!(texts["shop/src/use.ts"], "import { take } from \"./b\";\n");
    assert_eq!(texts.len(), 3, "{texts:?}");
    // Nobody there has it.
    let texts = moved(&files[..3], "take", "shop/src/b.ts");
    assert_eq!(
        texts["shop/src/index.ts"],
        "export function other() {\n  return 1;\n}\n"
    );
}

#[test]
fn a_default_export_and_a_type_stay_what_they_are() {
    let shows = |a: &str, text: &str| {
        let files = [
            ("shop/src/index.ts", a),
            ("shop/package.json", SHOP),
            ("app/use.ts", text),
        ];
        let texts = moved(&files, "take", "shop/src/b.ts");
        texts["shop/src/index.ts"].clone()
    };
    assert_eq!(
        shows(
            "export default class take {}\n",
            "import Any from \"@x/shop\";\n"
        ),
        "export { default } from \"./b\";\n"
    );
    assert_eq!(
        shows(
            "export interface take {}\n",
            "import type { take } from \"@x/shop\";\n"
        ),
        "export type { take } from \"./b\";\n"
    );
}

#[test]
fn an_item_takes_the_names_of_packages_along() {
    let a = "import { deep } from \"@x/shop\";\nimport x from \"x\";\nexport const take = () => deep(x);\n";
    let files = [
        ("app/a.ts", a),
        ("shop/package.json", SHOP),
        (
            "shop/src/index.ts",
            "export const deep = (x: unknown) => x;\n",
        ),
    ];
    assert_eq!(
        moved(&files, "take", "app/lib/b.ts")["app/lib/b.ts"],
        "import { deep } from \"@x/shop\";\nimport x from \"x\";\n\nexport const take = () => deep(x);\n"
    );
    // The package itself goes by the path.
    assert_eq!(
        moved(&files, "take", "shop/src/b.ts")["shop/src/b.ts"],
        "import { deep } from \"./index\";\nimport x from \"x\";\n\nexport const take = () => deep(x);\n"
    );
}
