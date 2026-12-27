/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! What ties an item to its module besides its name in the code.

use super::*;

const B: (&str, &str) = ("shop/b.py", "def b():\n    return 2\n");

/// The program had an application without its routes, and a table without its rows.
#[test]
fn what_the_old_module_fills_is_taken_from_there() {
    for (item, more) in [
        ("take = {}\n", "take[\"tea\"] = 3\n"),
        ("take = App()\n", "@take.route(\"/\")\ndef index(): pass\n"),
        ("take = Parser()\n", "take.add_argument(\"name\")\n"),
        (
            "def take(): pass\n",
            "x = 1\ntake.short_description = \"Takes\"\n",
        ),
        ("take = Group()\n", "register(take)\n"),
        (
            "take = Codes()\n",
            "def fill():\n    setattr(take, \"ok\", 200)\n\n\nfill()\n",
        ),
        (
            "def take(x): pass\n",
            "x = 1\n@take.register\ndef _(x: int): pass\n",
        ),
    ] {
        let a = format!("{item}\n\n{more}");
        let main = ("main.py", "from shop.a import take\n");
        let files = [("shop/a.py", a.as_str()), B, PACKAGE, main];
        let moved = moves(&files, "take", "shop/b.py").unwrap();
        assert_eq!(moved.problems, Vec::<String>::new(), "{more}");
        assert!(
            !moved.texts.contains_key("main.py"),
            "{more} {:?}",
            moved.texts
        );
        let told = "main.py goes on having `take` from shop/a.py, which does more with it";
        assert!(
            moved.notes.iter().any(|it| it.starts_with(told)),
            "{:?}",
            moved.notes
        );
    }
    // These only use it.
    for more in [
        "x = take\n",
        "print(take)\n",
        "def other(): return take\n",
        "if __name__ == \"__main__\":\n    take.run()\n",
    ] {
        let a = format!("take = {{}}\n\n\n{more}");
        let main = ("main.py", "from shop.a import take\n");
        let files = [("shop/a.py", a.as_str()), B, PACKAGE, main];
        let texts = moved(&files, "take", "shop/b.py");
        assert_eq!(texts["main.py"], "from shop.b import take\n", "{more}");
    }
    // Whoever loads both modules has both.
    let a = "take = {}\n\ntake[\"tea\"] = 3\nx = 1\n";
    let main = ("main.py", "from shop.a import take, x\n");
    let texts = moved(&[("shop/a.py", a), B, PACKAGE, main], "take", "shop/b.py");
    assert_eq!(
        texts["main.py"],
        "from shop.a import x\nfrom shop.b import take\n"
    );
}

/// `app = App()` and `from . import views` below it: the program had no routes.
#[test]
fn what_a_module_below_the_old_one_fills_is_taken_from_there() {
    let a = "from .c import App\n\ntake = App()\n\nfrom . import views  # noqa: E402,F401\n";
    let views = "from .a import take\n\n\n@take.route(\"/\")\ndef index(): pass\n";
    let main = "from shop.a import take\n";
    let files = [
        ("shop/a.py", a),
        B,
        PACKAGE,
        ("shop/views.py", views),
        ("shop/c.py", "class App: pass\n"),
        ("main.py", main),
    ];
    let moved = moves(&files, "take", "shop/b.py").unwrap();
    assert_eq!(moved.problems, Vec::<String>::new());
    assert!(!moved.texts.contains_key("main.py"), "{:?}", moved.texts);
    assert_eq!(
        moved.texts["shop/a.py"],
        "from . import views  # noqa: E402,F401\nfrom .b import take  # noqa: F401\n"
    );
    assert_eq!(moved.texts["shop/views.py"], views.replace(".a", ".b"));
    let told = "main.py goes on having `take` from shop/a.py, which loads shop/views.py, and that does more with it (shop/views.py:4:1 before the move)";
    assert!(moved.notes.iter().any(|it| it == told), "{:?}", moved.notes);
}

/// The route was gone, for nobody loaded its new module.
#[test]
fn an_item_that_registers_itself_is_loaded_as_before() {
    let core = (
        "shop/core.py",
        "from flask import App, Model\n\napp = App()\n\n\nclass Plugin:\n    def __init_subclass__(cls): pass\n\n\ndef listed(f):\n    ALL.append(f)\n    return f\n\n\ndef plain(f):\n    return f\n",
    );
    let package = ("shop/__init__.py", "from . import a\n");
    let keeps = |import: &str, item: &str| {
        let a = format!("{import}\n\n\n{item}\n\n\ndef other(): pass\n");
        let files = [("shop/a.py", a.as_str()), B, package, core];
        let text = moved(&files, "take", "shop/b.py")
            .remove("shop/a.py")
            .unwrap();
        text.contains("from .b import take  # noqa: F401\n")
    };
    for (import, item, is_kept) in [
        (
            "from .core import app",
            "@app.route(\"/\")\ndef take(): pass",
            true,
        ),
        (
            "from . import core",
            "@core.app.task\ndef take(): pass",
            true,
        ),
        ("from .core import Plugin", "class take(Plugin): pass", true),
        (
            "from .core import listed",
            "@listed\ndef take(): pass",
            true,
        ),
        ("from .core import plain", "@plain\ndef take(): pass", false),
        (
            "from django.dispatch import receiver",
            "@receiver(1)\ndef take(): pass",
            true,
        ),
        (
            "from django.db import models",
            "class take(models.Model): pass",
            true,
        ),
        (
            "from functools import cache",
            "@cache\ndef take(): pass",
            false,
        ),
        ("from x import Base", "class take(Base): pass", false),
        ("import os", "def take(): return os", false),
    ] {
        assert_eq!(keeps(import, item), is_kept, "{item}");
    }
    // Django loads the receivers by a function that it calls.
    let a = "from .core import listed\n\n\n@listed\ndef take(): pass\n";
    let apps = (
        "shop/apps.py",
        "def ready():\n    from . import a  # noqa: F401\n",
    );
    let files = [("shop/a.py", a), B, PACKAGE, core, apps];
    assert_eq!(
        moved(&files, "take", "shop/b.py")["shop/a.py"],
        "from .b import take  # noqa: F401\n"
    );
    // Everybody loads the new module too.
    let a = "from .core import app\n\n\n@app.route(\"/\")\ndef take(): pass\n";
    let both = ("shop/__init__.py", "from . import a, b\n");
    let files = [("shop/a.py", a), B, both, core];
    assert_eq!(moved(&files, "take", "shop/b.py")["shop/a.py"], "");
}

/// `/take` came in front of `/index`, and of two routes that fit the first one wins.
#[test]
fn another_order_of_the_routes_is_told() {
    let web = "class App:\n    def route(self, path): pass\n\n\napp = App()\n";
    let told = |names: [&str; 2], package: &str| {
        let route = |name: &str| format!("@app.route(\"/{name}\")\ndef {name}(): pass\n");
        let routes = names.map(route).join("\n\n");
        let a = format!("from .web import app\n\n\n{routes}");
        let files = [
            ("shop/a.py", a.as_str()),
            B,
            ("shop/web.py", web),
            ("shop/__init__.py", package),
        ];
        let notes = moves(&files, "take", "shop/b.py").unwrap().notes;
        let notes = notes.into_iter().filter(|it| it.contains(" before "));
        notes.collect::<Vec<_>>()
    };
    assert_eq!(
        told(["index", "take"], "from . import a\n"),
        ["`app` gets `take` before `index` now, as shop/a.py loads shop/b.py first"]
    );
    let none = Vec::<String>::new();
    assert_eq!(told(["take", "index"], "from . import a\n"), none);
    assert_eq!(told(["index", "take"], "from . import a, b\n"), none);
}

/// `Base.__subclasses__()` and `Base.metadata.create_all()` know the classes of loaded modules only.
#[test]
fn a_class_that_knows_those_below_it_keeps_them() {
    let user = ("use.py", "import shop\n\nshop.Base.__subclasses__()\n");
    let package = (
        "shop/__init__.py",
        "from . import a\nfrom .base import Base\n",
    );
    let base = ("shop/base.py", "class Base: pass\n");
    let a = "from .base import Base\n\n\nclass take(Base): pass\n\n\nclass other(Base): pass\n";
    let left = |files: &[(&str, &str)]| {
        let mut texts = moved(files, "take", "shop/b.py");
        texts.remove(files[0].0).unwrap()
    };
    let files = [("shop/a.py", a), B, package, base, user];
    assert!(left(&files).contains("from .b import take  # noqa: F401\n"));
    assert!(!left(&files[..4]).contains("import take"));
    // The other way round: whoever has the base has to load the classes.
    for (imports, item) in [
        (
            "from sqlalchemy.orm import DeclarativeBase\n\n\n",
            "class take(DeclarativeBase): pass",
        ),
        (
            "from sqlalchemy.orm import declarative_base\n\n",
            "take = declarative_base()",
        ),
    ] {
        let a = format!("{imports}{item}\n\n\nclass Person(take): pass\n");
        let main = ("main.py", "from shop.a import take\n");
        let moved = moves(&[("shop/a.py", &a), B, PACKAGE, main], "take", "shop/b.py").unwrap();
        assert!(!moved.texts.contains_key("main.py"), "{:?}", moved.texts);
        let told = "main.py goes on having `take` from shop/a.py, which does more with it";
        assert!(
            moved.notes.iter().any(|it| it.starts_with(told)),
            "{:?}",
            moved.notes
        );
    }
}

/// "fixture 'user' not found"
#[test]
fn a_fixture_stays_where_pytest_finds_it() {
    let fixture = "import pytest\n\n\n@pytest.fixture\ndef take():\n    return 1\n";
    let people = ("tests/people.py", "def b(): pass\n");
    let kept = "from people import take  # noqa: F401\n";
    let conftest = [("tests/conftest.py", fixture), people];
    let left = |files: &[(&str, &str)]| {
        let old = files[0].0;
        moved(files, "take", "tests/people.py").remove(old).unwrap()
    };
    assert_eq!(left(&conftest), kept);
    let plugins = ("conftest.py", "pytest_plugins = [\"tests.db\"]\n");
    let package = ("tests/__init__.py", "");
    let files = [("tests/db.py", fixture), people, plugins, package];
    assert!(
        left(&files).contains("import take  # noqa: F401\n"),
        "{}",
        left(&files)
    );
    let user = format!("{fixture}\n\ndef test_it(take):\n    assert take\n");
    assert!(left(&[("tests/test_a.py", &user), people]).starts_with(kept));
    assert_eq!(left(&[("tests/test_a.py", fixture), people]), "");
    // One in a `conftest.py` needs no import, and the file does not start with blank lines.
    let user = "import pytest\n\nfrom shop import x\n\n\n@pytest.fixture\ndef take():\n    return x\n\n\ndef test_it(take):\n    assert take\n";
    let shared = ("tests/conftest.py", "import pytest\n");
    let files = [("tests/test_a.py", user), shared, ("shop.py", "x = 1\n")];
    let texts = moved(&files, "take", "tests/conftest.py");
    assert_eq!(
        texts["tests/test_a.py"],
        "def test_it(take):\n    assert take\n"
    );
    // So does a hook, which is not called elsewhere.
    let hook = "def pytest_report_header(): pass\n";
    let files = [("tests/conftest.py", hook), people];
    let texts = moved(&files, "pytest_report_header", "tests/people.py");
    assert_eq!(
        texts["tests/conftest.py"],
        "from people import pytest_report_header  # noqa: F401\n"
    );
    // The other way round it is out of reach.
    let test = "import pytest\n\n\n@pytest.fixture\ndef seven():\n    return 7\n\n\ndef test_take(seven):\n    assert seven\n";
    assert_eq!(
        broken(
            &[("tests/test_a.py", test), people],
            "test_take",
            "tests/people.py"
        ),
        [
            "pytest gives the item `seven`, which it finds only in tests/test_a.py. Move `seven` first"
        ]
    );
}

/// The value of the old module stayed as it was.
#[test]
fn a_variable_that_gets_other_values_stays_one() {
    let a = "_url = None\n\n\ndef take(it):\n    global _url\n    _url = it\n";
    assert_eq!(
        broken(&[("shop/a.py", a), B, PACKAGE], "take", "shop/b.py"),
        [
            "the item gives `_url` of shop/a.py a value, and cannot do that from shop/b.py (shop/a.py:5:12)"
        ]
    );
    // From outside it is that of the new module, but the old one has a copy.
    let main = (
        "main.py",
        "from shop import a\n\na.take = 1\nprint(a.take)\n",
    );
    let files = [("shop/a.py", "take = 0\nother = 1\n"), B, PACKAGE, main];
    assert_eq!(
        moved(&files, "take", "shop/b.py")["main.py"],
        "from shop import b\n\nb.take = 1\nprint(b.take)\n"
    );
    let a = "take = 0\n\n\ndef other():\n    return take\n";
    assert_eq!(
        broken(&[("shop/a.py", a), B, PACKAGE, main], "take", "shop/b.py"),
        [
            "`take` gets another value from outside, and shop/a.py would not see it any more (main.py:3:1)"
        ]
    );
    let a = "LIMIT = 3\n\n\ndef take():\n    return LIMIT\n";
    let main = ("main.py", "import shop.a\n\nshop.a.LIMIT = 9\n");
    assert_eq!(
        broken(&[("shop/a.py", a), B, PACKAGE, main], "take", "shop/b.py"),
        [
            "`LIMIT` of shop/a.py gets another value from outside, and the item would not see it (main.py:3:1)"
        ]
    );
}

/// `KeyError: 'take'` when the module was loaded.
#[test]
fn a_module_that_looks_names_up_goes_on_having_the_item() {
    for more in [
        "LINE = \"{take}\".format(**globals())\n",
        "LINE = \"%(take)s\" % vars()\n",
        "def run(name):\n    return globals()[name]\n\n\nrun(\"take\")\n",
    ] {
        let a = format!("take = \"x\"\n\n{more}");
        let texts = moved(&[("shop/a.py", &a), B, PACKAGE], "take", "shop/b.py");
        let kept = "from shop.b import take  # noqa: F401\n";
        assert!(texts["shop/a.py"].starts_with(kept), "{texts:?}");
    }
    let a = "take = \"x\"\n\nNAMES = list(globals())\n";
    let texts = moved(&[("shop/a.py", a), B, PACKAGE], "take", "shop/b.py");
    assert_eq!(texts["shop/a.py"], "NAMES = list(globals())\n");
}

/// The constant pointed to another folder.
#[test]
fn an_item_that_asks_for_its_file_stays_in_the_folder() {
    let a = "from pathlib import Path\n\ntake = Path(__file__).parent\n";
    let deep = ("shop/deep/__init__.py", "");
    let files = [("shop/a.py", a), B, PACKAGE, deep];
    assert_eq!(
        broken(&files, "take", "shop/deep/b.py"),
        ["the item asks for the place of its file by `__file__`, and it goes to another folder"]
    );
    assert_eq!(moved(&files, "take", "shop/b.py").len(), 2);
}

#[test]
fn a_package_that_loads_on_demand_is_told() {
    let lazy = "from importlib import import_module\n\n_WHERE = {\"other\": \".a\", \"take\": \".a\"}\n\n\ndef __getattr__(name):\n    return getattr(import_module(_WHERE[name], __name__), name)\n";
    let files = [("shop/a.py", A), B, ("shop/__init__.py", lazy)];
    assert_eq!(
        broken(&files, "take", "shop/b.py"),
        ["this use of shop/a.py does not follow: the text \"take\" (shop/__init__.py:3:26)"]
    );
    let note = |text: &str| {
        let files = [("shop/a.py", A), B, PACKAGE, ("main.py", text)];
        let notes = moves(&files, "take", "shop/b.py").unwrap().notes;
        notes
            .iter()
            .any(|it| it.starts_with("main.py:") && it.contains("can mean the item"))
    };
    assert!(note("mock.patch.multiple(\"shop.a\", take=lambda: 1)\n"));
    assert!(note("m = import_module(\"shop.a\")\nm.take()\n"));
    assert!(note("M = \"shop.a\"\npatch(M + \".take\")\n"));
    assert!(!note("m = import_module(\"shop.a\")\nm.other(retake=1)\n"));
}
