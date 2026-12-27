/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The file that gets an item.

use super::*;

/// "`WebError` is unbound": the item stood in front of the first call, whatever that did.
#[test]
fn an_item_stands_only_in_front_of_code_that_can_come_to_it() {
    let a = "class Base(Exception): pass\n\n\nclass take(Base): pass\n";
    let gets = |a: &str, b: &str| {
        let files = [("shop/a.py", a), ("shop/b.py", b), PACKAGE];
        moved(&files, "take", "shop/b.py")
            .remove("shop/b.py")
            .unwrap()
    };
    let b = "import logging\n\nlogging.getLogger(__name__).addHandler(logging.NullHandler())\n\nfrom .a import take, Base\n\nALL = [\"take\"]\n";
    let text = gets(a, b);
    assert!(
        text.ends_with("ALL = [\"take\"]\n\n\nclass take(Base): pass\n"),
        "{text}"
    );
    // `T` is made first.
    let a = "from typing import TypeVar\n\nT = TypeVar(\"T\")\n\n\ndef take(it: T) -> T: pass\n\n\ndef other(it: T): pass\n";
    let b = "from typing import TypeVar\n\nfrom .a import take\n\nT = TypeVar(\"T\")\n\n\ndef page(it: T) -> T:\n    return take(it)\n";
    let text = gets(a, b);
    assert!(
        text.ends_with("    return take(it)\n\n\ndef take(it: T) -> T: pass\n"),
        "{text}"
    );
    // A property of what a class makes comes to it.
    let b = "from .a import take\n\n\nclass Config:\n    @property\n    def one(self):\n        return take()\n\n\nONE = Config().one\n";
    let text = gets("def take(): pass\n", b);
    let (item, user) = (text.find("def take").unwrap(), text.find("ONE = ").unwrap());
    assert!(item < user, "{text}");
}

/// `services.api.app.b` was a guess: the program starts in `src/services/api`.
#[test]
fn a_package_deep_in_the_sources_is_named_from_inside() {
    let a = "def take(): pass\n\n\ndef other(): return take()\n";
    let app = |folder: &str| {
        let [a_file, b, package] =
            ["a.py", "b.py", "__init__.py"].map(|it| format!("{folder}/{it}"));
        let files = [(a_file.as_str(), a), (&b, "x = 1\n"), (&package, "")];
        moved(&files, "take", &b).remove(&a_file).unwrap()
    };
    let rest = "\n\n\ndef other(): return take()\n";
    assert_eq!(
        app("src/services/api/app"),
        format!("from .b import take{rest}")
    );
    assert_eq!(app("src/app"), format!("from app.b import take{rest}"));
}

const TAKE: &str = "def take():\n    return 7\n";

#[test]
fn an_item_brings_its_imports() {
    for (imports, body, brought) in [
        ("import os\n", "os.sep", "import os\n"),
        (
            "import json  # type: ignore\n",
            "json.dumps",
            "import json  # type: ignore\n",
        ),
        ("import os; import sys\n", "sys.path", "import sys\n"),
        ("import os, sys as s\n", "s.path", "import sys as s\n"),
        (
            "import os.path\nimport os.other\n",
            "os.path.sep",
            "import os.path\n",
        ),
        (
            "from .c import (\n    x,\n    y as z,\n)\n",
            "z",
            "from .c import y as z\n",
        ),
        (
            "from . import c as deep\n",
            "deep.x",
            "from . import c as deep\n",
        ),
        (
            "from .c import x\nimport os\n",
            "os.sep, x",
            "import os\n\nfrom .c import x\n",
        ),
        ("from .c import *\n", "x * 2", "from .c import x\n"),
        (
            "from tkinter import *\n",
            "print(Tk())",
            "from tkinter import *\n",
        ),
        (
            "try:\n    import msvcrt\nexcept ImportError:\n    msvcrt = None\n",
            "msvcrt",
            "try:\n    import msvcrt\nexcept ImportError:\n    msvcrt = None\n",
        ),
        (
            "import sys\nif sys.version_info > (3, 11):\n    import tomllib\nelse:\n    import tomli as tomllib\n",
            "tomllib",
            "import sys\n\nif sys.version_info > (3, 11):\n    import tomllib\nelse:\n    import tomli as tomllib\n",
        ),
    ] {
        let item = format!("def take():\n    return {body}\n");
        let a = format!("{imports}\n\n{item}");
        assert_eq!(gets(&a, ""), format!("{brought}\n\n{item}"), "{imports}");
        let crlf = |text: &str| text.replace('\n', "\r\n");
        assert_eq!(
            gets(&crlf(&a), ""),
            crlf(&format!("{brought}\n\n{item}")),
            "{imports}"
        );
    }
    // What it imports itself stays there.
    let item = "def take():\n    import winreg\n    from .c import x\n    return winreg, x\n";
    assert_eq!(gets(item, ""), item);
    let docstring =
        "\"\"\"Use it so:\n    import shop\n\"\"\"\n\n\ndef take(shop):\n    return shop\n";
    assert_eq!(gets(docstring, ""), "def take(shop):\n    return shop\n");
}

/// Half of the functions in real projects use something of their own file, and could not move.
#[test]
fn an_item_imports_what_stays_in_the_old_file() {
    let item = "def take(a: Kind):\n    return LIMIT, _help(a), LIMIT\n";
    let rest = "LIMIT = 5\n\n\nclass Kind: pass\n\n\ndef _help(a): pass\n";
    let a = format!("{rest}\n\n{item}");
    let import = "from shop.a import Kind, LIMIT, _help\n";
    assert_eq!(gets(&a, ""), format!("{import}\n\n{item}"));
    let relative = format!("from .c import x\n\n{a}");
    let b = "from .c import y\n";
    let import = "from .a import Kind, LIMIT, _help\n";
    assert_eq!(gets(&relative, b), format!("{b}{import}\n\n{item}"));
    // Only the type checker needs this one, and the old file goes on using the item.
    let item = "def take(a: \"Kind\"):\n    return a\n";
    let a =
        format!("class Kind:\n    x = 1\n\n\n{item}\n\ndef other():\n    return take(Kind())\n");
    let imports =
        "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from shop.a import Kind\n";
    assert_eq!(gets(&a, ""), format!("{imports}\n\n{item}"));
}

/// Django showed the name of the function in place of its description.
#[test]
fn what_sets_the_item_up_goes_along() {
    let item = "def take():\n    pass\n\n\ntake.short_description = \"Takes\"\ntake.a.b = 1\n";
    let other = "def other():\n    pass\n";
    let a = format!("{item}\n\n{other}");
    let files = [("shop/a.py", a.as_str()), PACKAGE];
    let texts = moved(&files, "take", "shop/b.py");
    assert_eq!(texts["shop/b.py"], item);
    assert_eq!(texts["shop/a.py"], other);
    // Something else is between them.
    let a = format!("def take():\n    pass\n\n\n{other}\n\ntake.x = 1\n");
    let moved = moves(&[("shop/a.py", &a), PACKAGE], "take", "shop/b.py").unwrap();
    let told = "shop/a.py still sets a part of `take`, and shop/b.py alone does not have that";
    assert!(moved.notes.iter().any(|it| it == told), "{:?}", moved.notes);
}

#[test]
fn a_module_that_does_something_while_it_loads_is_told() {
    let notes = |a: &str, b: &str| {
        let files = [
            ("shop/a.py", a),
            ("shop/b.py", b),
            ("shop/use.py", "import shop.b\n"),
            PACKAGE,
        ];
        let mut notes = moves(&files, "take", "shop/b.py").unwrap().notes;
        notes.retain(|it| it.contains("while it loads"));
        notes
    };
    let a = "LIMIT = 3\n\n\ndef take():\n    return LIMIT\n\n\n";
    for (code, is_told) in [
        ("main()\n", true),
        ("if LIMIT:\n    main()\n", true),
        ("with LIMIT:\n    pass\n    main()\n", true),
        ("if __name__ == \"__main__\":\n    main()\n", false),
        ("\"Text.\"\n", false),
        ("x = main()\n", false),
        (
            "try:\n    import os\nexcept ImportError:\n    os = None\n",
            false,
        ),
    ] {
        let told = notes(&format!("def main(): pass\n\n\n{a}{code}"), "x = 1\n");
        assert_eq!(!told.is_empty(), is_told, "{code} {told:?}");
    }
    assert_eq!(
        notes(&format!("{a}print(1)\n"), "x = 1\n"),
        [
            "shop/b.py and shop/use.py load shop/a.py now, which does something while it loads \
             (shop/a.py:4:1)"
        ]
    );
    let a = "def take():\n    pass\n\n\nx = [take]\n";
    assert_eq!(
        notes(a, "print(1)\n"),
        ["shop/a.py loads shop/b.py now, which does something while it loads (shop/b.py:1:1)"]
    );
}

#[test]
fn what_only_annotations_need_stays_for_them() {
    let a = "from __future__ import annotations\n\nfrom typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from .c import x\n\n\ndef take(it: x) -> None:\n    pass\n";
    assert_eq!(gets(a, ""), a);
    let b = "\"\"\"Of b.\"\"\"\nimport os\n\nif os:\n    pass\n";
    assert_eq!(
        gets(a, b),
        "\"\"\"Of b.\"\"\"\nimport os\nfrom typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from .c import x\n\nif os:\n    pass\n\n\ndef take(it: \"x\") -> None:\n    pass\n"
    );
    let b = "from __future__ import annotations\nfrom typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from .c import y\n";
    assert_eq!(
        gets(a, b),
        "from __future__ import annotations\nfrom typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from .c import y, x\n\n\ndef take(it: x) -> None:\n    pass\n"
    );
}

/// It went to the end of the file, below the code that needs it.
#[test]
fn an_item_stands_in_front_of_the_code_that_needs_it() {
    let main = "def main():\n    print(take())\n\n\nif __name__ == \"__main__\":\n    main()\n";
    assert_eq!(
        gets(TAKE, &format!("from shop.a import take\n\n\n{main}")),
        main.replace("\n\n\nif", &format!("\n\n\n{TAKE}\n\nif"))
    );
    let table =
        "import os\n\n\ndef table():\n    return take()\n\n\n# All of it.\nTABLE = table()\n";
    assert_eq!(
        gets(TAKE, &format!("from .a import take\n{table}")),
        table.replace("# All", &format!("{TAKE}\n\n# All"))
    );
    assert_eq!(gets(TAKE, "x = 1\n"), format!("x = 1\n\n\n{TAKE}"));
    let limit = "take = 5\n";
    assert_eq!(gets(limit, "import os\n"), "import os\n\ntake = 5\n");
    assert_eq!(gets(limit, OTHER), format!("{OTHER}\n\ntake = 5\n"));
}

#[test]
fn the_new_module_no_longer_imports_the_item() {
    for (before, after) in [
        ("from .a import take\nx = 1\n", "x = 1\n"),
        ("from .a import take; x = 1\n", "x = 1\n"),
        (
            "from .a import other, take\nx = 1\n",
            "from .a import other\nx = 1\n",
        ),
        (
            "import os\nif TYPE_CHECKING:\n    from .a import take\nx = 1\n",
            "import os\nx = 1\n",
        ),
        (
            "def f():\n    from .a import take\n    take()\n",
            "def f():\n    take()\n",
        ),
        (
            "from . import a\nx = a\ndef f():\n    a.take()\n",
            "from . import a\nx = a\ndef f():\n    take()\n",
        ),
    ] {
        let a = format!("{TAKE}\n\n{OTHER}");
        assert_eq!(gets(&a, before), format!("{after}\n\n{TAKE}"), "{before}");
    }
}

#[test]
fn a_list_of_names_gets_the_item() {
    let a = format!("__all__ = [\"take\"]\n\n\n{TAKE}");
    for (before, after) in [
        ("[\"x\"]", "[\"x\", \"take\"]"),
        ("('x', 'y')", "('x', 'y', 'take')"),
        (
            "[\n    \"x\",  # it's the first\n]",
            "[\n    \"x\",  # it's the first\n    \"take\",\n]",
        ),
        ("[]", "[\"take\"]"),
        ("()", "(\"take\",)"),
        ("\"x\", \"y\"", "\"x\", \"y\", \"take\""),
        (
            "[\"x\"] + other.__all__",
            "[\"x\", \"take\"] + other.__all__",
        ),
        ("other.__all__", "other.__all__"),
    ] {
        let b = |list: &str| {
            format!("from . import c as other\n\n__all__ = {list}\nCOLORS = [\"x\"]\n")
        };
        assert_eq!(
            gets(&a, &b(before)),
            format!("{}\n\n{TAKE}", b(after)),
            "{before}"
        );
    }
    // Nobody had said that others are to have it.
    let b = "__all__ = [\"x\"]\nx = 1\n";
    assert_eq!(gets(TAKE, b), format!("{b}\n\n{TAKE}"));
}

#[test]
fn an_item_can_have_decorators_and_comments() {
    let item = "# On take.\n@cache\n@wraps(\n    x,\n)\nasync def take(\n    a: int = 1,\n):\n    # Бер\u{451}т.\n    return a  # end\n";
    let a = format!(
        "# coding: utf-8\n\nfrom functools import cache, wraps\nfrom .c import x\n\n\n{item}\n\n{OTHER}"
    );
    assert_eq!(
        gets(&a, ""),
        format!("from functools import cache, wraps\n\nfrom .c import x\n\n\n{item}")
    );
    let overloads = "@overload\ndef take(a: int): ...\n@overload\ndef take(a: str): ...\ndef take(a): return a\n";
    let a = format!("from typing import overload\n\n\n{overloads}");
    assert_eq!(gets(&a, ""), a);
}
