/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! Names of modules, and of things in the new one.

use super::*;

/// `shop.b.other` of the new module itself had no `shop` there.
#[test]
fn the_new_module_by_its_whole_name_is_not_needed() {
    let a = "import shop.b\nimport shop.c\n\n\ndef take():\n    return shop.b.b() + shop.c.x\n";
    let files = [
        ("shop/a.py", a),
        ("shop/b.py", "def b():\n    return 2\n"),
        ("shop/c.py", "x = 1\n"),
        PACKAGE,
    ];
    assert_eq!(
        moved(&files, "take", "shop/b.py")["shop/b.py"],
        "import shop.c\n\n\ndef b():\n    return 2\n\n\ndef take():\n    return b() + shop.c.x\n"
    );
}

/// `line = line(n)` had no value for the second one.
#[test]
fn a_thing_of_the_new_module_can_be_covered_in_the_item() {
    let told = |item: &str| {
        let a = format!("from . import b\n\n\n{item}");
        let b = ("shop/b.py", "def line(n): pass\n");
        broken(&[("shop/a.py", &a), b, PACKAGE], "take", "shop/b.py")
    };
    assert_eq!(
        told("def take(n):\n    line = b.line(n)\n    return line\n"),
        ["the item has something else by the name `line`, which it uses of shop/b.py"]
    );
    assert_eq!(
        told("def take(n):\n    return b.line(n)\n"),
        Vec::<String>::new()
    );
}

/// "the item has another name for `line` of shop/b.py"
#[test]
fn a_thing_of_the_new_module_gets_its_name_there() {
    let told = |item: &str| {
        let a = format!("from .b import line as row\n\n\n{item}");
        let b = ("shop/b.py", "def line(n): pass\n");
        let moved = moves(
            &[("shop/a.py", a.as_str()), b, PACKAGE],
            "take",
            "shop/b.py",
        )
        .unwrap();
        let text = moved.texts.get("shop/b.py").cloned().unwrap_or_default();
        (text, moved.problems)
    };
    assert_eq!(
        told("def take(): return row(1) + row.x\n"),
        (
            "def line(n): pass\n\n\ndef take(): return line(1) + line.x\n".to_string(),
            Vec::new()
        )
    );
    // The item has a `line` of its own.
    let (_, problems) = told("def take(line): return row(line)\n");
    assert_eq!(
        problems[0],
        "the item has another name for `line` of shop/b.py"
    );
}

/// `import moved_585` "could not be resolved" beside other tests that import from there.
#[test]
fn a_plain_import_goes_by_a_folder_that_others_use() {
    let files = [
        ("src/a.py", A),
        ("src/b.py", "x = 1\n"),
        ("tests/test_a.py", "import a\n\na.take()\na.other()\n"),
        ("tests/test_b.py", "import b\n"),
    ];
    let moved = moves(&files, "take", "src/b.py").unwrap();
    assert_eq!(
        moved.texts["tests/test_a.py"],
        "import a\nimport b\n\nb.take()\na.other()\n"
    );
    assert_eq!(moved.known, ["a", "b"]);
}

/// git ignores the file, and the node does not have it.
#[test]
fn a_file_that_a_build_makes_is_known() {
    let files = [
        (
            "shop/a.py",
            "from ._version import version\n\n\ndef take():\n    return version\n",
        ),
        (".gitignore", "_version.py\n"),
        ("shop/_version.py", "version = 1\n"),
        ("shop/util/b.py", "def b(): pass\n"),
        ("shop/util/__init__.py", ""),
        PACKAGE,
    ];
    let moved = moves(&files, "take", "shop/util/b.py").unwrap();
    assert_eq!(moved.problems, Vec::<String>::new());
    assert_eq!(moved.known, [".._version"]);
}
