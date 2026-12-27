/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! Names that mean one thing here and another one there.

use super::*;

/// `a.py` and the new `b.py` once `take` has gone.
fn both(a: &str, b: &str) -> (String, String) {
    let c = "x = 1\nclass Kind: pass\ndef dumps(x): pass\ndef sum(x): pass\n";
    let files = [
        ("shop/a.py", a),
        ("shop/b.py", b),
        ("shop/c.py", c),
        PACKAGE,
    ];
    let mut texts = moved(&files, "take", "shop/b.py");
    let left = texts.remove("shop/a.py").unwrap_or_default();
    (left, texts.remove("shop/b.py").unwrap_or_default())
}

fn refuses(a: &str, b: &str) -> Vec<String> {
    let c = ("shop/c.py", "def sum(x): pass\n");
    broken(
        &[("shop/a.py", a), ("shop/b.py", b), c, PACKAGE],
        "take",
        "shop/b.py",
    )
}

/// `take(range(3))` gave ['x', 'y'].
#[test]
fn a_function_of_python_can_be_another_one_there() {
    assert_eq!(
        refuses("def take(x):\n    return list(x)\n", "def list(x): pass\n"),
        ["`list` is another one in shop/b.py than in shop/a.py"]
    );
    assert_eq!(
        refuses(
            "from .c import sum\n\n\ndef take(x):\n    return sum(x)\n",
            "def b(x):\n    return sum(x)\n"
        ),
        ["shop/b.py uses the `sum` of Python, and the item needs another one"]
    );
    let files = [
        ("shop/a.py", "def format(x): pass\n"),
        ("shop/b.py", "def b(x):\n    return format(x)\n"),
        PACKAGE,
    ];
    assert_eq!(
        broken(&files, "format", "shop/b.py"),
        ["shop/b.py uses the `format` of Python, and would have the item in its place"]
    );
}

/// "`logger` is another one", and most functions that log could not move.
#[test]
fn what_both_modules_declare_alike_is_the_same() {
    for (imports, line) in [
        ("import logging", "it = logging.getLogger(__name__)"),
        ("from typing import TypeVar", "it = TypeVar(\"it\")"),
        ("import os", "it = 10"),
        ("import os", "def it():\n    return os.sep.strip()"),
        ("import os", "LIMIT = 10\nit = (LIMIT, -2, \"a\")"),
    ] {
        let a = format!("{imports}\n\n{line}\n\n\ndef take():\n    return it\n");
        let b = format!("{imports}\n\n{line}\n\n\ndef b():\n    return it\n");
        let (_, new) = both(&a, &b);
        assert_eq!(new, format!("{b}\n\ndef take():\n    return it\n"));
    }
    // Each module has a table of its own, which others fill.
    for line in [
        "it = Router()\n",
        "it = {}\n",
        "it = [1]\n",
        "it = object()\n",
    ] {
        let a = format!("{line}\n\ndef take():\n    return it\n");
        assert_eq!(
            refuses(&a, line),
            ["`it` is another one in shop/b.py than in shop/a.py"]
        );
    }
    // The same words, and other things by them.
    let a = "LIMIT = 1\n\n\ndef it():\n    return LIMIT\n\n\ndef take():\n    return it()\n";
    let b = a.replace("LIMIT = 1", "LIMIT = 2").replace("take", "b");
    assert_eq!(
        refuses(a, &b),
        ["`it` is another one in shop/b.py than in shop/a.py"]
    );
    // Each module makes a logger of its own.
    let a = "import logging\n\nlog = logging.getLogger(__name__)\n\n\ndef take():\n    log.info(1)\n\n\ndef other():\n    log.info(2)\n";
    assert_eq!(
        both(a, "").1,
        "import logging\n\nlog = logging.getLogger(__name__)\n\n\ndef take():\n    log.info(1)\n"
    );
}

#[test]
fn a_thing_from_outside_can_have_several_ways() {
    for (one, other, name) in [
        (
            "from collections.abc import Callable",
            "from typing import Callable",
            "Callable",
        ),
        ("import os.path as osp", "from os import path as osp", "osp"),
        (
            "import xml.etree.ElementTree as ET",
            "from xml.etree import ElementTree as ET",
            "ET",
        ),
    ] {
        let a = format!("{one}\n\n\ndef take():\n    return {name}\n");
        let b = format!("{other}\n\n\ndef b():\n    return {name}\n");
        assert_eq!(
            both(&a, &b).1,
            format!("{b}\n\ndef take():\n    return {name}\n")
        );
    }
}

/// The item got `json` in place of the faster one.
#[test]
fn an_import_brings_what_can_replace_it() {
    let head =
        "import json\n\ntry:\n    import simplejson as json\nexcept ImportError:\n    pass\n";
    let item = "def take():\n    return json.dumps(1)\n";
    assert_eq!(
        both(&format!("{head}\n\n{item}"), "").1,
        format!("{head}\n\n{item}")
    );
    // Two values of one block are of one block.
    let head = "try:\n    import fast\n\n    HAS = True\n    VERSION = fast.version\nexcept ImportError:\n    HAS = False\n    VERSION = None\n";
    let item = "def take():\n    return HAS and VERSION\n";
    assert_eq!(
        both(&format!("{head}\n\n{item}"), "").1,
        format!("{head}\n\n{item}")
    );
    let head = "from tkinter import *\nfrom tkinter.ttk import *\n";
    let item = "def take():\n    return Label(side=LEFT)\n";
    assert_eq!(
        both(&format!("{head}\n\n{item}"), "").1,
        format!("{head}\n\n{item}")
    );
}

/// `date: date` hid the class, and `Literal["text"]` was a use of the function `text`.
#[test]
fn a_name_is_used_where_python_looks_it_up() {
    let gets = |a: &str| both(a, "").1;
    let a = "from datetime import date\n\n\nclass take:\n    date: date\n    limit = limit\n    def f(self, x=limit): pass\n\n\nlimit = 1\n";
    let new = gets(
        &a.replace("limit = 1\n", "")
            .replace("from datetime", "limit = 1\nfrom datetime"),
    );
    assert!(
        new.contains("from datetime import date\n") && new.contains("import limit\n"),
        "{new}"
    );
    let a = "from typing import Annotated, Literal\n\n\ndef page(): pass\n\n\ndef take(x: Literal[\"page\"], y: Annotated[int, \"page\"]): pass\n";
    assert!(!gets(a).contains("import page"), "{}", gets(a));
    let a = "from typing import TYPE_CHECKING, cast\n\nif TYPE_CHECKING:\n    from .c import Kind\n\n\ndef take(x):\n    return cast(\"Kind\", x)\n";
    assert!(
        gets(a).contains("if TYPE_CHECKING:\n    from .c import Kind\n"),
        "{}",
        gets(a)
    );
    let a = "from .c import x\n\n\ndef take():\n    return [x for x in x]\n";
    assert!(gets(a).starts_with("from .c import x\n"));
}

/// Pydantic, dataclasses and old versions of Python read the annotations.
#[test]
fn annotations_stay_what_they_were() {
    // The new file does not get `from __future__ import annotations` for the classes that it has.
    let a = "from __future__ import annotations\n\n\nclass take:\n    after: take | None\n    size: int\n\n    def last(self) -> take: ...\n";
    assert_eq!(
        both(a, "import os\n").1,
        "import os\n\n\nclass take:\n    after: \"take | None\"\n    size: int\n\n    def last(self) -> \"take\": ...\n"
    );
    // The old file had it when the code ran.
    let head = "from __future__ import annotations\n\nfrom typing import TYPE_CHECKING\n\n";
    let block = "if TYPE_CHECKING:\n    from .c import x\n";
    let rest = "class Order:\n    of: take\n    x: x\n";
    let a = format!("{head}{block}\n\nclass take: pass\n\n\n{rest}");
    assert_eq!(
        both(&a, "").0,
        format!("{head}from .b import take\n\n{block}\n\n{rest}")
    );
    // Unless neither file could be loaded then.
    let a =
        "from __future__ import annotations\n\n\nclass take: pass\n\n\ndef total(it: take): pass\n";
    let (old, _) = both(a, "from .a import total\n\nx = total\n");
    assert_eq!(
        old,
        "from __future__ import annotations\n\nfrom typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from .b import take\n\n\ndef total(it: take): pass\n"
    );
}

#[test]
fn an_item_can_go_by_its_new_module_already() {
    let a = "from . import b\n\n\ndef take():\n    from .b import b as late\n    from .b import b\n    return b.b() + 1\n";
    let new = "def b():\n    return 2\n";
    let a = a.replace("    from .b import b as late\n    from .b import b\n", "");
    assert_eq!(
        both(&a, new).1,
        format!("{new}\n\ndef take():\n    return b() + 1\n")
    );
    let a = "def take():\n    from .b import b\n\n    return b() + 1\n";
    assert_eq!(
        both(a, new).1,
        format!("{new}\n\ndef take():\n    return b() + 1\n")
    );
    // An example in its text.
    let a = "def take(n):\n    \"\"\"Takes.\n\n    >>> from shop.a import take\n    >>> take(1)\n    \"\"\"\n";
    assert_eq!(both(a, "").1, a.replace("shop.a", "shop.b"));
}

/// "Model" is not defined
#[test]
fn a_type_in_quotes_outside_of_an_annotation_comes_along() {
    let c = ("shop/c.py", "class Model: pass\n");
    let b = ("shop/b.py", "x = 1\n");
    for (value, has_model) in [
        ("Optional[\"Model\"]", true),
        ("dict[str, list[\"Model\"]]", true),
        ("Literal[\"Model\"]", false),
        ("Optional[Literal[\"Model\"]]", false),
        ("TABLE[\"Model\"]", false),
    ] {
        let a = format!(
            "from typing import Literal, Optional\n\nfrom .c import Model\n\nTABLE = {{}}\ntake = {value}\n\n\ndef other(x: Model): pass\n"
        );
        let files = [("shop/a.py", a.as_str()), b, c, PACKAGE];
        let text = &moves(&files, "take", "shop/b.py").unwrap().texts["shop/b.py"];
        assert_eq!(text.contains("from .c import Model"), has_model, "{text}");
    }
}

/// What the type checker is told of the line with both names holds for each of them.
#[test]
fn a_comment_for_the_type_checker_goes_along() {
    let main = "from shop.a import take, other  # pyright: ignore[reportPrivateUsage]\n";
    let files = [
        ("shop/a.py", A),
        ("shop/b.py", "def b(): pass\n"),
        PACKAGE,
        ("main.py", main),
    ];
    assert_eq!(
        moved(&files, "take", "shop/b.py")["main.py"],
        "from shop.a import other  # pyright: ignore[reportPrivateUsage]\nfrom shop.b import take  # pyright: ignore[reportPrivateUsage]\n"
    );
}

/// The sign behind the import was left alone on its line.
#[test]
fn a_statement_goes_with_the_sign_behind_it() {
    let files = [
        ("shop/a.py", A),
        (
            "shop/b.py",
            "from .a import take;  # here\nimport os\n\n\ndef b():\n    return take()\n",
        ),
        PACKAGE,
    ];
    let text = &moved(&files, "take", "shop/b.py")["shop/b.py"];
    assert!(text.starts_with("import os\n"), "{text}");
}

/// KeyError: 'handle_post'
#[test]
fn an_item_that_its_module_looks_up_by_a_made_name_stays_there() {
    let b = ("shop/b.py", "def b(): pass\n");
    for (looks, is_kept) in [
        (
            "def run(name): return globals()[\"take_\" + name]()\n",
            true,
        ),
        (
            "def run(name): return globals()[f\"{name}_post\"]()\n",
            true,
        ),
        (
            "def run(name): return getattr(sys.modules[__name__], \"take_%s\" % name)()\n",
            true,
        ),
        (
            "def run(name): return globals()[\"give_\" + name]()\n",
            false,
        ),
        ("def run(name): return TABLE[\"take_\" + name]()\n", false),
    ] {
        let a = format!("import sys\n\n\ndef take_post(): pass\n\n\n{looks}");
        let text = &moved(&[("shop/a.py", &a), b, PACKAGE], "take_post", "shop/b.py")["shop/a.py"];
        assert_eq!(text.contains("import take_post"), is_kept, "{text}");
    }
}

/// "Expected indented block"
#[test]
fn a_list_in_a_block_leaves_no_empty_one() {
    let a = "import sys\n\n__all__ = [\"other\"]\nif sys.version_info >= (3, 8):\n    __all__ += [\"take\"]\n\n\ndef take(): pass\n\n\ndef other(): pass\n";
    let files = [("shop/a.py", a), ("shop/b.py", "def b(): pass\n"), PACKAGE];
    assert_eq!(
        moved(&files, "take", "shop/b.py")["shop/a.py"],
        "import sys\n\n__all__ = [\"other\"]\nif sys.version_info >= (3, 8):\n    pass\n\n\ndef other(): pass\n"
    );
}

/// `str = str` in a module for two versions of Python was "another one".
#[test]
fn a_name_that_is_itself_is_that_of_python() {
    let a = "def take(it):\n    return str(it)\n";
    let told = |b: &str| {
        broken(
            &[("shop/a.py", a), ("shop/b.py", b), PACKAGE],
            "take",
            "shop/b.py",
        )
    };
    assert_eq!(told("str = str\n"), Vec::<String>::new());
    assert_eq!(
        told("str = bytes\n"),
        ["`str` is another one in shop/b.py than in shop/a.py"]
    );
}

/// There is a `cast` in SQL too, and its text is no type.
#[test]
fn only_what_typing_has_reads_a_text_as_a_type() {
    let c = ("shop/c.py", "class Row: pass\n\n\ndef cast(a, b): pass\n");
    let has_row = |import: &str, code: &str| {
        let a = format!(
            "{import}\nfrom .c import Row\n\n\ndef take(it): return {code}\n\n\ndef other(): return Row\n"
        );
        let files = [
            ("shop/a.py", a.as_str()),
            ("shop/b.py", "x = 1\n"),
            c,
            PACKAGE,
        ];
        moved(&files, "take", "shop/b.py")["shop/b.py"].contains("Row\n")
    };
    assert!(has_row("from typing import cast", "cast(\"Row\", it)"));
    assert!(has_row("import typing as t", "t.cast(\"Row\", it)"));
    assert!(!has_row("from .c import cast", "cast(\"Row\", it)"));
}

/// Two imports of one name: the last one wins, when it works.
#[test]
fn of_two_imports_of_a_name_the_last_one_counts() {
    let speed = ("shop/speed.py", "def dumps(x): pass\n");
    let take = "def take(): return json.dumps(1)\n";
    let guarded =
        "import json\n\ntry:\n    from . import speed as json\nexcept ImportError:\n    pass\n\n\n";
    let a = format!("{guarded}{take}");
    let b = (
        "shop/b.py",
        "import json\n\n\ndef b(): return json.dumps(2)\n",
    );
    let files = [("shop/a.py", a.as_str()), b, speed, PACKAGE];
    assert_eq!(
        broken(&files, "take", "shop/b.py"),
        ["`json` is another one in shop/b.py than in shop/a.py"]
    );
    let same = format!("{guarded}def b(): return json.dumps(2)\n");
    let files = [
        ("shop/a.py", a.as_str()),
        ("shop/b.py", &same),
        speed,
        PACKAGE,
    ];
    assert_eq!(
        moved(&files, "take", "shop/b.py")["shop/b.py"],
        format!("{same}\n\n{take}")
    );
    let a = format!("import json\nfrom . import speed as json\n\n\n{take}");
    let files = [
        ("shop/a.py", a.as_str()),
        ("shop/b.py", "x = 1\n"),
        speed,
        PACKAGE,
    ];
    let text = &moved(&files, "take", "shop/b.py")["shop/b.py"];
    assert!(
        text.starts_with("from . import speed as json\n\n"),
        "{text}"
    );
}
