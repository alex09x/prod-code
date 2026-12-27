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

/// `a` once `take` has gone to `b.py`.
fn leaves(a: &str) -> String {
    let files = [("shop/a.py", a), ("shop/b.py", ""), PACKAGE];
    moved(&files, "take", "shop/b.py")
        .remove("shop/a.py")
        .unwrap()
}

const TAKE: &str = "def take():\n    return 7\n";
const USE: &str = "def other():\n    return take()\n";

#[test]
fn an_import_comes_below_the_header_of_a_file() {
    for (header, with) in [
        ("", "from shop.b import take\n\n\n"),
        (
            "import os\n\n\n",
            "import os\n\nfrom shop.b import take\n\n\n",
        ),
        (
            "from .c import x\n\n\n",
            "from .c import x\nfrom .b import take\n\n\n",
        ),
        (
            "\"\"\"Of a.\"\"\"\n\n\n",
            "\"\"\"Of a.\"\"\"\n\nfrom shop.b import take\n\n\n",
        ),
        (
            "# Copyright 2020 Он\n\n",
            "# Copyright 2020 Он\n\nfrom shop.b import take\n\n\n",
        ),
        (
            "# On other.\n",
            "from shop.b import take\n\n\n# On other.\n",
        ),
        (
            "from __future__ import annotations\nimport os\n\n\n",
            "from __future__ import annotations\nimport os\nfrom shop.b import take\n\n\n",
        ),
        (
            "import sys\n\nsys.path.insert(0, \"lib\")\nimport os\n\n\n",
            "import sys\n\nsys.path.insert(0, \"lib\")\nimport os\n\nfrom shop.b import take\n\n\n",
        ),
        // The path has to be there first.
        (
            "import os\nimport sys\n\nsys.path.insert(0, \"lib\")\n\n\n",
            "import os\nimport sys\n\nsys.path.insert(0, \"lib\")\n\nfrom shop.b import take\n\n\n",
        ),
    ] {
        let after = format!("{with}{USE}");
        let own = ("shop/c.py", "x = 1\n");
        let before = format!("{header}{USE}\n\n{TAKE}");
        let files = [("shop/a.py", before.as_str()), PACKAGE, own];
        let texts = moved(&files, "take", "shop/b.py");
        assert_eq!(texts["shop/a.py"], after, "{header}");
    }
}

#[test]
fn an_import_is_there_only_for_a_use() {
    for text in [
        "\"\"\"take\"\"\"\n",
        "# take\nx = 1\n",
        "x.take()\n",
        "def f(take):\n    return take\n",
    ] {
        assert_eq!(leaves(&format!("{text}\n\n{TAKE}")), text);
    }
    let text = "class A:\n    size = take()\n";
    assert_eq!(
        leaves(&format!("{TAKE}\n\n{text}")),
        format!("from shop.b import take\n\n\n{text}")
    );
}

/// `(\"other\")` is a text, and the package could not be loaded.
/// Everything between the two lists was gone.
#[test]
fn a_list_in_several_parts_loses_only_the_item() {
    let text = |first: &str, second: &str| {
        format!(
            "__all__ = [{first}]\n\nPI = 3\n\n\ndef edge(): pass\n\n\n{second}def last(): pass\n"
        )
    };
    for (before, after) in [
        (
            ("\"edge\"", "__all__ += [\"take\"]\n\n\n"),
            ("\"edge\"", ""),
        ),
        (
            ("\"edge\", \"take\"", "__all__ += [\"last\"]\n\n\n"),
            ("\"edge\"", "__all__ += [\"last\"]\n\n\n"),
        ),
        (
            ("\"take\"", "__all__ += [\"last\"]\n\n\n"),
            ("", "__all__ += [\"last\"]\n\n\n"),
        ),
    ] {
        let a = format!("{}\n\n{TAKE}", text(before.0, before.1));
        let texts = moved(&[("shop/a.py", &a), PACKAGE], "take", "shop/b.py");
        assert_eq!(texts["shop/a.py"], text(after.0, after.1));
    }
}

#[test]
fn a_list_of_names_loses_the_item_and_stays_a_list() {
    for (before, after) in [
        ("(\"take\", \"other\")", "(\"other\",)"),
        ("(\"other\", \"take\")", "(\"other\",)"),
        ("(\"other\", \"take\",)", "(\"other\",)"),
        ("('other',\n           'take')", "('other',)"),
        ("(\"take\",)", "()"),
        ("[\"take\"]", "[]"),
        ("\"take\",", "()"),
        ("[\n    \"take\",\n]", "[\n]"),
        ("[\"take\", *core.__all__]", "[*core.__all__]"),
        ("\"take\", \"other\"", "\"other\","),
        (
            "[\n    \"other\",  # keep\n    \"take\",  # old\n]",
            "[\n    \"other\",  # keep\n]",
        ),
        ("core.__all__", "core.__all__"),
    ] {
        let text = |list: &str| {
            format!(
                "from . import core\n\n__all__ = {list}\nMODES = [\"take\", \"give\"]\n\n\n{OTHER}"
            )
        };
        let a = format!("{}\n\n{TAKE}", text(before));
        let files = [
            ("shop/a.py", a.as_str()),
            ("shop/core.py", "__all__ = [\"x\"]\nx = 1\n"),
            PACKAGE,
        ];
        let texts = moved(&files, "take", "shop/b.py");
        assert_eq!(texts["shop/a.py"], text(after), "{before}");
    }
}

#[test]
fn the_lines_around_an_item_stay_apart() {
    let three = format!("x = 1\n\n\n{TAKE}\n\n{OTHER}");
    assert_eq!(leaves(&three), format!("x = 1\n\n\n{OTHER}"));
    assert_eq!(leaves(&format!("{TAKE}\n\n{OTHER}")), OTHER);
    assert_eq!(leaves(&format!("{OTHER}\n\n{TAKE}")), OTHER);
    assert_eq!(leaves("x = 1\ntake = 5\ny = 2\n"), "x = 1\ny = 2\n");
    assert_eq!(leaves(TAKE), "");
}
