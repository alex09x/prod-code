/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Files that load each other after a move.

use super::*;

/// What is wrong when `take` goes from `a.js`, which has the `rest` too, to `b.js`, which uses it.
fn told(item: &str, rest: &str) -> Vec<String> {
    let a = format!("{item}\n{rest}export const other = 1;\n");
    let b = "import { other } from \"./a.js\";\nexport const b = () => other;\n";
    broken(&[("a.js", &a), ("b.js", b)], "take", "b.js")
}

const TAKE: &str = "export const take = 7;\n";

#[test]
fn what_a_file_needs_while_it_loads_has_to_be_there() {
    for (rest, place) in [
        ("export const x = [take];\n", "3:19"),
        ("export const x = [1].map(() => take);\n", "3:32"),
        ("export const x = (() => take)();\n", "3:25"),
        ("const make = () => take;\nmake();\n", "3:20"),
        (
            "function make() {\n  return take;\n}\nexport const x = make();\n",
            "4:10",
        ),
        (
            "class Shop {\n  price = take;\n}\nexport const x = new Shop();\n",
            "4:11",
        ),
        (
            "class Shop {\n  constructor() {\n    take;\n  }\n}\nnew Shop();\n",
            "5:5",
        ),
        ("class Shop {\n  static price = take;\n}\n", "4:18"),
    ] {
        let late = format!(
            "a.js needs `take` of b.js while it loads, and b.js loads a.js first (a.js:{place})"
        );
        assert_eq!(told(TAKE, rest), [late], "{rest}");
    }
    let class = "export class take {}\n";
    assert_eq!(told(class, "export class Shop extends take {}\n").len(), 1);
}

#[test]
fn what_a_file_needs_later_can_come_later() {
    for rest in [
        "export const x = () => take;\n",
        "export default take;\n",
        "export function x() {\n  return [take];\n}\n",
        "app.get(\"/\", () => take);\n",
        "class Shop {\n  price = take;\n}\n",
        "class Shop {\n  read() {\n    return take;\n  }\n}\nnew Shop();\n",
        // It calls itself, and nobody else does.
        "function make() {\n  return make(take);\n}\n",
    ] {
        assert_eq!(told(TAKE, rest), Vec::<String>::new(), "{rest}");
    }
    let a = format!("{TAKE}export default take;\nexport const other = 1;\n");
    let b = "import { other } from \"./a.js\";\nexport const b = () => other;\n";
    let texts = moved(&[("a.js", &a), ("b.js", b)], "take", "b.js");
    assert_eq!(
        texts["a.js"],
        "import { take } from \"./b.js\";\n\nexport { take as default };\nexport const other = 1;\n"
    );
    // A function is there before the code of its file has run.
    let function = "export function take() {}\n";
    assert_eq!(
        told(function, "export const x = take();\n"),
        Vec::<String>::new()
    );
}

/// The programs stopped with "Cannot access 'defaults' before initialization".
#[test]
fn what_a_call_needs_while_a_file_loads_has_to_be_there() {
    let told = |config: &str, feature: &str| {
        let config = format!("import {{ take }} from \"./flags.js\";\n\n{config}");
        let files = [
            (
                "flags.js",
                "export const take = { beta: false };\nexport const other = 1;\n",
            ),
            ("config.js", config.as_str()),
            ("feature.js", feature),
            ("main.js", "import \"./feature.js\";\n"),
        ];
        broken(&files, "take", "feature.js")
    };
    let feature =
        "import { config } from \"./config.js\";\n\nexport const isBeta = () => config.beta;\n";
    for (config, place) in [
        (
            "const loader = {\n  load() {\n    return { ...take };\n  },\n};\n\nexport const config = loader.load();\n",
            "5:17",
        ),
        (
            "const loader = {\n  load: () => take,\n};\n\nexport const config = loader.load();\n",
            "4:15",
        ),
        (
            "class Loader {\n  static load() {\n    return take;\n  }\n}\n\nexport const config = Loader.load();\n",
            "5:12",
        ),
        (
            "class Loader {\n  static load = () => take;\n}\n\nexport const config = Loader.load();\n",
            "4:23",
        ),
        (
            "class Loader {\n  constructor() {\n    this.x = take;\n  }\n}\nclass More extends Loader {}\nexport const config = new More();\n",
            "5:14",
        ),
        (
            "export const config = (() => {\n  const one = () => take;\n  return one();\n})();\n",
            "4:21",
        ),
        ("export const config = `${take}`;\n", "3:26"),
        (
            "const tag = () => take;\nexport const config = tag``;\n",
            "3:19",
        ),
        (
            "export const config = new Promise((done) => done(take));\n",
            "3:50",
        ),
    ] {
        assert_eq!(
            told(config, feature),
            [format!(
                "config.js needs `take` of feature.js while it loads, and feature.js runs later when \
                 main.js is loaded (config.js:{place})"
            )],
            "{config}"
        );
    }
    // Nobody can tell what `create` does with a function.
    assert_eq!(
        told(
            "export const config = create((set) => ({ user: take }));\n",
            feature
        ),
        [
            "config.js can need `take` of feature.js while it loads, and feature.js runs later when \
             main.js is loaded (config.js:3:48)"
        ]
    );
    for config in [
        "export const config = memo(() => take);\n",
        "export const config = { load: () => take };\n",
        "export const config = {};\napp.get(\"/\", () => take);\n",
        "export const config = {};\nexport function* all() {\n  yield take;\n}\nall();\n",
        "const later = () => take;\nexport const config = { later };\n",
        "class Loader {\n  load() {\n    return take;\n  }\n}\nexport const config = new Loader();\n",
    ] {
        assert_eq!(told(config, feature), Vec::<String>::new(), "{config}");
    }
}

#[test]
fn a_way_back_can_lead_through_other_files() {
    let a = "export const take = 7;\nexport const other = [take];\n";
    let c = "import { other } from \"./a.js\";\nexport const c = () => other;\n";
    let b = "import { c } from \"./c.js\";\nexport const b = () => c;\n";
    let files = [("a.js", a), ("b.js", b), ("c.js", c)];
    assert_eq!(
        broken(&files, "take", "b.js"),
        ["a.js needs `take` of b.js while it loads, and b.js loads a.js first (a.js:3:23)"]
    );
    // An import of a type loads nothing.
    let a = "export const take = 7;\nexport const other = [take];\nexport type Other = number;\n";
    let b = "import { Other } from \"./a\";\nexport const b: Other = 1;\n";
    assert_eq!(moved(&[("a.ts", a), ("b.ts", b)], "take", "b.ts").len(), 2);
    // It was so before.
    let a =
        "import { c } from \"./c.js\";\nexport const take = 7;\nexport const other = () => c;\n";
    let c = "import { take } from \"./a.js\";\nexport const c = [take];\n";
    let b = "import { c } from \"./c.js\";\nexport const b = () => c;\n";
    let files = [("a.js", a), ("b.js", b), ("c.js", c)];
    assert_eq!(moved(&files, "take", "b.js").len(), 3);
}
