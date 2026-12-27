/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! The files that show the item by a star, or have it by one.

use super::*;

#[test]
fn a_file_goes_on_showing_the_item_to_others() {
    let shows = |a: &str, star: &str, b: &str| {
        let files = [
            ("shop/a.py", a),
            ("shop/__init__.py", star),
            ("shop/b.py", b),
        ];
        let texts = moved(&files, "take", "shop/b.py");
        texts
            .get("shop/__init__.py")
            .cloned()
            .unwrap_or("-".to_string())
    };
    assert_eq!(
        shows(A, "from .a import *\nVERSION = 1\n", ""),
        "from .a import *\nfrom .b import take\nVERSION = 1\n"
    );
    assert_eq!(shows(A, "from .a import *\nfrom .b import *\n", ""), "-");
    // Its own one hides that of the star.
    assert_eq!(shows(A, "from .a import *\ndef take(): pass\n", ""), "-");
    // The star did not show it.
    let hidden = format!("__all__ = [\"other\"]\n\n\n{A}");
    let b = "__all__ = [\"b\"]\nb = 1\n";
    let files = [
        ("shop/a.py", hidden.as_str()),
        ("shop/__init__.py", "from .a import *\n"),
        ("shop/b.py", b),
    ];
    let texts = moved(&files, "take", "shop/b.py");
    assert_eq!(texts.keys().collect::<Vec<_>>(), ["shop/a.py", "shop/b.py"]);
    assert!(texts["shop/b.py"].starts_with(b), "{texts:?}");
    let private = "__all__ = [\"_take\"]\n\n\ndef _take():\n    pass\n";
    let files = [
        ("shop/a.py", private),
        ("shop/__init__.py", "from .a import *\n"),
        ("shop/b.py", b),
    ];
    let texts = moved(&files, "_take", "shop/b.py");
    assert_eq!(
        texts["shop/__init__.py"],
        "from .a import *\nfrom .b import _take\n"
    );
    assert!(
        texts["shop/b.py"].starts_with("__all__ = [\"b\", \"_take\"]\n"),
        "{texts:?}"
    );
}

/// A program that has everything by a star and does not use the item needs no line for it.
#[test]
fn a_program_with_a_star_gets_a_line_only_for_a_use() {
    let left = |name: &str, text: &str| {
        let files = [
            ("shop/a.py", A),
            ("shop/b.py", "x = 1\n"),
            PACKAGE,
            (name, text),
        ];
        !moved(&files, "take", "shop/b.py").contains_key(name)
    };
    let star = "from shop.a import *\n\n";
    for (name, code, is_left) in [
        ("run.py", "print(other())\n", true),
        (
            "run.py",
            "def f(): pass\n\nif __name__ == \"__main__\":\n    f()\n",
            true,
        ),
        ("tests/test_a.py", "def test_a(): assert other()\n", true),
        ("run.py", "print(take())\n", false),
        ("tests/conftest.py", "print(other())\n", false),
        // Somebody can name it in a text: `DJANGO_SETTINGS_MODULE=settings`.
        ("settings.py", "DEBUG = True\n", false),
    ] {
        assert_eq!(
            left(name, &format!("{star}{code}")),
            is_left,
            "{name} {code}"
        );
    }
}

/// "cannot import name 'take' from 'shop'": it had the item by two stars.
#[test]
fn a_star_over_a_star_goes_on_showing_the_item() {
    let files = [
        ("shop/a.py", A),
        ("shop/b.py", "def b(): pass\n"),
        ("shop/api.py", "from .a import *\n"),
        ("shop/__init__.py", "from .api import *\n"),
        ("main.py", "from shop import take\n"),
    ];
    let texts = moved(&files, "take", "shop/b.py");
    assert_eq!(
        texts["shop/api.py"],
        "from .a import *\nfrom .b import take\n"
    );
    assert_eq!(texts.len(), 3, "{texts:?}");
    // It shows the lists of others.
    let a = format!("__all__ = [\"take\", \"other\"]\n\n\n{A}");
    let api = "from . import a\nfrom .a import *\n\n__all__ = a.__all__ + [\"x\"]\nx = 1\n";
    let files = [
        ("shop/a.py", a.as_str()),
        files[1],
        ("shop/api.py", api),
        files[3],
        files[4],
    ];
    let texts = moved(&files, "take", "shop/b.py");
    assert_eq!(
        texts["shop/api.py"],
        "from . import a\nfrom .a import *\nfrom .b import take\n\n__all__ = a.__all__ + [\"x\", \"take\"]\nx = 1\n"
    );
}

/// The line made the package import itself.
#[test]
fn a_star_gets_no_line_that_python_cannot_run() {
    let star = "from .a import *\n\nVERSION = 1\n";
    let b = "from . import VERSION\n\nx = VERSION\n";
    let files = [
        ("shop/a.py", A),
        ("shop/__init__.py", star),
        ("shop/b.py", b),
    ];
    let moved = moves(&files, "take", "shop/b.py").unwrap();
    assert_eq!(moved.problems, Vec::<String>::new());
    assert_eq!(moved.texts.len(), 2, "{:?}", moved.texts);
    assert!(
        moved
            .notes
            .iter()
            .any(|it| it.starts_with("shop/__init__.py: no longer has `take`")),
        "{:?}",
        moved.notes
    );
    // Somebody needs it there.
    let user = ("use.py", "from shop import take\n");
    let files = [files[0], files[1], files[2], user];
    let told = broken(&files, "take", "shop/b.py");
    assert!(
        told[0].starts_with("use.py has `take` from shop/__init__.py, which gets it no more."),
        "{told:?}"
    );
}
