/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a move cannot do, and what it would break.

use super::super::plan;
use super::*;

/// The type checker said "unknown import symbol": nothing behind the loop is ever there.
#[test]
fn a_script_that_never_ends_is_no_module() {
    let b = "import time\n\nwhile True:\n    time.sleep(1)\n";
    let files = [("shop/a.py", A), ("shop/b.py", b), PACKAGE];
    assert_eq!(
        moved(&files, "take", "shop/b.py")["shop/b.py"],
        "import time\n\n\ndef take():\n    return 7\n\n\nwhile True:\n    time.sleep(1)\n"
    );
    let user = ("main.py", "from shop.a import take\n");
    assert_eq!(
        broken(&[files[0], files[1], PACKAGE, user], "take", "shop/b.py"),
        ["main.py would load shop/b.py, which never comes to its end (shop/b.py:8:1)"]
    );
    let ends = b.replace("sleep(1)", "sleep(1)\n    break");
    let files = [files[0], ("shop/b.py", &ends), PACKAGE, user];
    assert!(
        moved(&files, "take", "shop/b.py")["shop/b.py"].ends_with("def take():\n    return 7\n")
    );
}

/// `title()` printed the text of the other one.
#[test]
fn an_item_that_covers_a_name_of_a_star_is_told() {
    let colors = ("shop/colors.py", "def take(): pass\n");
    let told = |b: &str| {
        let files = [("shop/a.py", A), ("shop/b.py", b), colors, PACKAGE];
        broken(&files, "take", "shop/b.py")
    };
    assert_eq!(
        told("from .colors import *\n\n\ndef b(): return take()\n"),
        ["shop/b.py uses another `take`, which a star brings"]
    );
    assert_eq!(told("from .colors import *\n"), Vec::<String>::new());
    assert_eq!(
        told("from .a import *\n\n\ndef b(): return take()\n"),
        Vec::<String>::new()
    );
}

/// The program lost what only the import of the item had loaded: `REG.append("x")` ran no more.
#[test]
fn a_module_that_nobody_loads_any_more_is_told() {
    let a = "from . import plugins\n\n\ndef take():\n    return plugins.n\n\n\ndef other(): pass\n";
    let plugins = "from .reg import REG\n\nREG.append(\"x\")\nn = 1\n";
    let files = [
        ("shop/a.py", a),
        ("shop/b.py", "def b(): pass\n"),
        ("shop/plugins.py", plugins),
        ("shop/reg.py", "REG = []\n"),
        ("main.py", "from shop.a import other\n"),
        PACKAGE,
    ];
    let notes = moves(&files, "take", "shop/b.py").unwrap().notes;
    let told = "main.py and shop/a.py no longer load shop/plugins.py, which does something while it loads (shop/plugins.py:3:1)";
    assert!(notes.iter().any(|it| it == told), "{notes:?}");
}

/// `close()` went on clearing the one of the old module.
#[test]
fn a_variable_that_only_functions_set_is_told() {
    let a = "def take(name):\n    global _conn\n    _conn = name\n\n\n";
    let told = |rest: &str, b: &str| {
        let a = format!("{a}{rest}");
        let files = [("shop/a.py", a.as_str()), ("shop/b.py", b), PACKAGE];
        broken(&files, "take", "shop/b.py")
    };
    let is_told = [
        "the item gives `_conn` of shop/a.py a value, and cannot do that from shop/b.py (shop/a.py:2:12)",
    ];
    let b = "def b(): pass\n";
    assert_eq!(
        told("def close():\n    global _conn\n    _conn = 0\n", b),
        is_told
    );
    assert_eq!(told("def conn(): return _conn\n", b), is_told);
    assert_eq!(told("def other(): pass\n", "_conn = 1\n"), is_told);
    assert_eq!(told("def other(): pass\n", b), Vec::<String>::new());
}

const B: &str = "b = 2\n";

#[test]
fn a_move_without_a_sane_result_is_refused() {
    let from = |a: &str, b: &str| {
        refused(
            &[("shop/a.py", a), ("shop/b.py", b), PACKAGE],
            "take",
            "shop/b.py",
        )
    };
    for (a, b, why) in [
        (
            "take, other = 1, 2\n",
            B,
            "line 1 of shop/a.py declares take, other together. Give each a declaration of its own first",
        ),
        (
            "x = 1; take = 2\n",
            B,
            "`take` shares a line of shop/a.py with other code. Separate them first",
        ),
        (
            "def take(): pass\n\n\nx = 1\ntake = 2\n",
            B,
            "`take` gets a value at line 5 of shop/a.py too. Put these declarations next to each other first",
        ),
        (
            "class A:\n    def take(self): pass\n",
            B,
            "`take` is inside `A`, and a move takes what is at the top of a file",
        ),
        (
            "if x:\n    def take(): pass\n",
            B,
            "`take` is inside another statement, and a move takes what is at the top of a file",
        ),
        (A, "def take(): pass\n", "shop/b.py already declares `take`"),
        (
            A,
            "from .c import take\n",
            "shop/b.py already declares `take`",
        ),
        (
            A,
            "from .a import take as pull\n",
            "shop/b.py calls `take` by the name `pull`. Give it one name first",
        ),
        ("def take(:\n", B, "cannot read shop/a.py as code"),
    ] {
        let said = from(a, b);
        assert!(said.starts_with(why), "{said}");
    }
}

#[test]
fn a_name_that_the_item_needs_is_told() {
    let a = "LIMIT = 5\n\n\ndef take():\n    return LIMIT\n";
    let other = "\n\ndef other():\n    return take()\n";
    let both = format!("{a}{other}");
    let files = [("shop/a.py", both.as_str()), ("shop/b.py", B), PACKAGE];
    assert_eq!(
        broken(&files, "take", "shop/b.py"),
        [
            "the item uses `LIMIT` of shop/a.py, and shop/a.py uses the item, so that each would import the other. Move `LIMIT` first",
            "it uses `LIMIT` and does not have it (shop/b.py)",
        ]
    );
    let changed = format!("{a}\n\ndef more():\n    global LIMIT\n    LIMIT = 6\n");
    let files = [("shop/a.py", changed.as_str()), ("shop/b.py", B), PACKAGE];
    assert_eq!(
        broken(&files, "take", "shop/b.py")[0],
        "a function of shop/a.py gives `LIMIT` another value, and the item would not see it (shop/a.py:9:12)"
    );
    let main = "def take():\n    return LIMIT\n\n\nif __name__ == \"__main__\":\n    LIMIT = 5\n";
    let files = [("shop/a.py", main), ("shop/b.py", B), PACKAGE];
    assert_eq!(
        broken(&files, "take", "shop/b.py")[0],
        "shop/a.py has `LIMIT` only when it is the program, and the item needs it"
    );
    // It would mean another one there.
    let files = [("shop/a.py", a), ("shop/b.py", "LIMIT = 60\n"), PACKAGE];
    assert_eq!(
        broken(&files, "take", "shop/b.py"),
        ["`LIMIT` is another one in shop/b.py than in shop/a.py"]
    );
    let from = |module: &str| format!("from .{module} import load\n");
    let (one, two) = (
        from("one") + "\n\ndef take():\n    return load()\n",
        from("two"),
    );
    let lib = "def load(): pass\n";
    let files = [
        ("shop/a.py", one.as_str()),
        ("shop/b.py", two.as_str()),
        ("shop/one.py", lib),
        ("shop/two.py", lib),
        PACKAGE,
    ];
    assert_eq!(
        broken(&files, "take", "shop/b.py"),
        ["`load` is another one in shop/b.py than in shop/a.py"]
    );
    // By another way it is the same.
    let files = [
        files[0],
        files[1],
        files[2],
        ("shop/two.py", "from .one import *\n"),
        PACKAGE,
    ];
    assert_eq!(moved(&files, "take", "shop/b.py").len(), 2);
}

#[test]
fn a_use_that_cannot_follow_is_told() {
    let a = format!("__all__ = [\"other\"]\n\n\n{A}\n\n__all__.append(\"take\")\n");
    let files = [("shop/a.py", a.as_str()), ("shop/b.py", B), PACKAGE];
    assert_eq!(
        broken(&files, "take", "shop/b.py"),
        ["`__all__` still gets `take` (shop/a.py:8:16)"]
    );
    // The module `shop.take` takes the name when it is loaded.
    let package = ("shop/__init__.py", "from .take import take\n");
    let files = [("shop/take.py", A), ("shop/b.py", B), package];
    let told = broken(&files, "take", "shop/b.py");
    assert!(
        told[0].starts_with("`take` of shop/__init__.py becomes the module"),
        "{told:?}"
    );
    assert_eq!(told.len(), 1, "{told:?}");
    // It takes what a test replaces from another module now.
    let a = "from .c import load\n\n\ndef take():\n    return load()\n";
    let test = "from shop import a\n@patch(\"shop.a.load\")\ndef test(it):\n    setattr(a, \"load\", it)\n";
    let files = [
        ("shop/a.py", a),
        ("shop/b.py", B),
        ("shop/c.py", "def load(): pass\n"),
        ("test_a.py", test),
        PACKAGE,
    ];
    let moved = moves(&files, "take", "shop/b.py").unwrap();
    let told = |place: &str| {
        let told = format!(
            "test_a.py:{place} replaces `load` of shop/a.py, and `take` takes it from shop/b.py now"
        );
        moved.notes.contains(&told)
    };
    assert!(told("4:16") && !told("2:9"), "{:?}", moved.notes);
    // Nothing else in the old module has it from there.
    assert_eq!(
        moved.texts["test_a.py"],
        test.replace("shop.a.load", "shop.b.load")
    );
    let more = format!("{a}\n\ndef other():\n    return load()\n");
    let mut files = files;
    files[0].1 = &more;
    let moved = moves(&files, "take", "shop/b.py").unwrap();
    assert!(!moved.texts.contains_key("test_a.py"));
    assert!(
        moved
            .notes
            .iter()
            .any(|it| it.starts_with("test_a.py:2:9 replaces"))
    );
    let stub = ("shop/a.pyi", "def take() -> int: ...\n");
    let files = [("shop/a.py", A), ("shop/b.py", B), stub, PACKAGE];
    assert_eq!(
        broken(&files, "take", "shop/b.py"),
        ["it describes shop/a.py and still has `take` (shop/a.pyi)"]
    );
}

#[test]
fn what_python_says_when_it_runs_is_said_before() {
    // Each imports the other one at its top.
    let a = "def take():\n    return 7\n\n\ndef other():\n    return take()\n";
    let b = "from .a import other\n\n\ndef b():\n    return other()\n";
    let files = [("shop/a.py", a), ("shop/b.py", b), PACKAGE];
    let told = broken(&files, "take", "shop/b.py");
    assert_eq!(
        told,
        [
            "shop/b.py needs `other` of shop/a.py while that is still loading, when shop/a.py is loaded first (shop/b.py:1:1)",
            "shop/a.py needs `take` of shop/b.py while that is still loading, when shop/b.py is loaded first (shop/a.py:1:1)",
        ]
    );
    // The new module has what the class needs, but further down.
    let a = "from .c import Base\n\n\nclass take(Base):\n    pass\n";
    let b = "from .a import take\n\nx = take()\nfrom .c import Base\n";
    let c = ("shop/c.py", "class Base:\n    pass\n");
    let files = [("shop/a.py", a), ("shop/b.py", b), c, PACKAGE];
    let told = broken(&files, "take", "shop/b.py");
    assert_eq!(
        told,
        ["shop/b.py needs `Base` before it has it (shop/b.py:1:12)"]
    );
    let a = "take = 5\n\n\ndef more():\n    global take\n    take += 1\n";
    let files = [("shop/a.py", a), PACKAGE];
    assert_eq!(
        broken(&files, "take", "shop/b.py"),
        ["a function gives `take` a value, which is an import now (shop/a.py:5:12)"]
    );
}

#[test]
fn a_file_that_nobody_can_read_is_told() {
    let ws = Workspace::new(&[("shop/a.py", A), PACKAGE]);
    let text = b"# -*- coding: latin-1 -*-\nfrom .a import take  # \xfcber\n";
    std::fs::write(ws.path("shop/use.py"), text).unwrap();
    let plan = plan(
        &ws.root(),
        &ws.path("shop/a.py"),
        &ws.path("shop/b.py"),
        (1, 5),
    );
    assert_eq!(
        plan.unwrap().problems,
        ["shop/use.py is not in UTF-8 and is not changed, and it can have `take`"]
    );
}
