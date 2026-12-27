/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! What a move leaves as it is and tells.

use super::*;

const B: (&str, &str) = ("shop/b.py", "def b():\n    return 2\n");

fn notes(files: &[(&str, &str)]) -> Vec<String> {
    notes_to(files, "shop/b.py")
}

fn notes_to(files: &[(&str, &str)], to: &str) -> Vec<String> {
    let moved = moves(files, "take", to).unwrap();
    assert_eq!(moved.problems, Vec::<String>::new());
    let texts = moved.texts.keys().map(|it| format!("{it}: "));
    let texts: Vec<String> = texts.collect();
    let is_change = |it: &String| texts.iter().any(|file| it.starts_with(file.as_str()));
    let notes = moved.notes.into_iter().filter(|it| !is_change(it));
    notes.collect()
}

/// The program printed nothing after the move, for the code that it started could not run.
#[test]
fn an_import_in_a_text_is_told() {
    let told = |main: &str| notes(&[("shop/a.py", A), B, PACKAGE, ("main.py", main)]);
    assert_eq!(
        told("CODE = \"\"\"\nfrom shop.a import other, take\nprint(take())\n\"\"\"\n"),
        ["main.py:2:1 imports `shop.a.take` in a text, and is not changed"]
    );
    assert_eq!(
        told("run([\"python\", \"-c\", \"from shop.a import take; take()\"])\n"),
        ["main.py:1:23 imports `shop.a.take` in a text, and is not changed"]
    );
    assert_eq!(
        told("X = '''from shop.a import (\n    take,\n)'''\n"),
        ["main.py:1:8 imports `shop.a.take` in a text, and is not changed"]
    );
    for main in [
        "from shop.a import take\n\nX = \"from shop.a import other\"\n",
        "X = \"from shop.b import take\"\n",
        "X = \"from shop.a import takes\"\n",
    ] {
        assert_eq!(told(main), Vec::<String>::new(), "{main}");
    }
    // The text of the old module can show how to use it.
    let a = format!("\"\"\"Numbers.\n\n    from shop.a import take\n\"\"\"\n\n\n{A}");
    assert_eq!(
        notes(&[("shop/a.py", &a), B, PACKAGE]),
        ["shop/a.py:3:5 imports `shop.a.take` in a text, and is not changed"]
    );
}

/// With the type checker off nobody said a word.
#[test]
fn a_module_that_an_object_has_is_told() {
    let told = |main: &str| notes(&[("shop/a.py", A), B, PACKAGE, ("main.py", main)]);
    let is_told = "can mean the item, as shop/a.py is `a` in the file, and is not changed";
    assert_eq!(
        told(
            "class K:\n    from shop import a\n\n    def f(self):\n        return self.a.take()\n"
        ),
        [format!("main.py:5:16 {is_told}")]
    );
    assert_eq!(
        told("from shop import a\n\n\nclass K:\n    a = a\n\n\nK.a.take()\n"),
        [format!("main.py:8:1 {is_told}")]
    );
    for main in [
        "import shop.a\nfrom shop import a\n\nshop.a.take()\na.take()\n",
        "from shop import a\n\na.other.take()\nx.b.take()\n",
    ] {
        assert_eq!(told(main), Vec::<String>::new(), "{main}");
    }
}

/// `getattr(a, "handle_" + name)` did not find the item, and nothing told so.
#[test]
fn a_module_that_is_used_as_a_whole_is_told() {
    let told = |main: &str| notes(&[("shop/a.py", A), B, PACKAGE, ("main.py", main)]);
    let is_told = "uses shop/a.py as a whole, and can look for the item there";
    for (main, place) in [
        ("from shop import a\n\ngetattr(a, name)()\n", "3:9"),
        ("import shop.a\n\nload(shop.a)\n", "3:6"),
        ("from shop import a\n\nMODULES = [a]\n", "3:12"),
    ] {
        assert_eq!(told(main), [format!("main.py:{place} {is_told}")], "{main}");
    }
    for main in [
        "from shop import a\n\ngetattr(a, \"other\")()\na.other()\n",
        "import shop.a\n\nload(shop)\nshop.a.take()\n",
        "from shop import a\n\npatch.object(a, \"other\", 1)\n",
    ] {
        assert_eq!(told(main), Vec::<String>::new(), "{main}");
    }
}

/// The list of the plug-ins lacked one, for it went through what the module has.
#[test]
fn a_module_that_goes_through_its_names_is_told() {
    let told = |code: &str| {
        let a = format!("import inspect\nimport sys\n\n\nclass take: pass\n\n\n{code}");
        notes(&[("shop/a.py", &a), B, PACKAGE])
    };
    let is_told = "goes through all that the module has, and no longer finds the item there";
    for (code, place) in [
        ("ALL = [it for it in globals().values()]\n", "8:21"),
        ("ALL = list(globals().items())\n", "8:12"),
        ("for name in dir(): print(name)\n", "8:13"),
        (
            "def f(): return inspect.getmembers(sys.modules[__name__])\n",
            "8:17",
        ),
    ] {
        assert_eq!(
            told(code),
            [format!("shop/a.py:{place} {is_told}")],
            "{code}"
        );
    }
    for code in [
        "globals()[\"x\"] = 1\n",
        "x = \"y\" in globals()\n",
        "def f(): return vars()\n",
        "def f(x): return dir(x)\n",
    ] {
        assert_eq!(told(code), Vec::<String>::new(), "{code}");
    }
}

/// `__name__` is that of the new module, which matters for all but a logger.
#[test]
fn the_name_of_the_module_is_told() {
    let told = |code: &str| {
        let a = format!("import logging\n\n\ndef take(): return {code}\n");
        notes(&[("shop/a.py", &a), B, PACKAGE])
    };
    assert_eq!(told("__name__"), ["`__name__` in the item is `shop.b` now"]);
    assert_eq!(told("logging.getLogger(__name__)"), Vec::<String>::new());
}

/// `python shop/a.py` had worked, and ended with "No module named 'shop'".
#[test]
fn a_program_that_looks_elsewhere_for_a_module_is_told() {
    let ends = "\n\nif __name__ == \"__main__\":\n    print(take())\n";
    let a = format!("{A}{ends}");
    assert_eq!(
        notes(&[("shop/a.py", &a), B, PACKAGE]),
        [
            "shop/a.py imports `shop.b` now. `python -m shop.a` finds that, and `python shop/a.py` \
             does not look there"
        ]
    );
    let script = format!("#!/usr/bin/env python3\n{A}\n\nprint(take())\n");
    assert_eq!(
        notes(&[("tools/run.py", &script), B, PACKAGE]),
        [
            "tools/run.py imports `shop.b` now. `python -m tools.run` finds that, and `python \
             tools/run.py` does not look there"
        ]
    );
    let c = ("shop/c.py", "x = 1\n");
    for before in ["from shop.c import x\n", "from .c import x\n"] {
        let a = format!("{before}\n\n{a}");
        assert_eq!(
            notes(&[("shop/a.py", &a), B, c, PACKAGE]),
            Vec::<String>::new()
        );
    }
    let module = "def take(): pass\n\n\ndef other(): return take()\n";
    assert_eq!(
        notes(&[("shop/a.py", module), B, PACKAGE]),
        Vec::<String>::new()
    );
    // What is beside a file at the top is found in both ways.
    let beside = notes_to(&[("a.py", &a), ("b.py", B.1)], "b.py");
    assert_eq!(beside, Vec::<String>::new());
    let main = [("shop/__main__.py", a.as_str()), ("shop/cli.py", B.1)];
    assert_eq!(
        notes_to(&main, "shop/cli.py"),
        [
            "shop/__main__.py imports `cli` now. `python shop` finds that, and `python -m shop` \
             does not look there"
        ]
    );
}

/// `it.type(value)`: a text could not be called.
#[test]
fn annotations_that_become_texts_are_told() {
    let item = "class take:\n    port: int = 80\n";
    let late = "from __future__ import annotations\n\n\ndef b(): pass\n";
    let reads = "from dataclasses import fields\n\nfrom shop.a import take\n\nx = [it.type for it in fields(take)]\n";
    let told = |item: &str, b: &str, main: &str| {
        notes(&[
            ("shop/a.py", item),
            ("shop/b.py", b),
            PACKAGE,
            ("main.py", main),
        ])
    };
    assert_eq!(
        told(item, late, reads),
        [
            "the annotations of `take` are texts in shop/b.py, which has `from __future__ import \
             annotations`, and main.py reads annotations"
        ]
    );
    let plain = "from shop.a import take\n";
    let none = Vec::<String>::new();
    assert_eq!(told(item, late, plain), none);
    assert_eq!(told(item, B.1, reads), none);
    assert_eq!(told("class take: pass\n", late, reads), none);
    let both = format!("from __future__ import annotations\n\n\n{item}");
    assert_eq!(told(&both, late, reads), none);
}
