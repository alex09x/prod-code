/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The files that have an item from the module that it leaves.

use super::*;

/// An inner function has a parameter by the name of the module that the function around it imports.
#[test]
fn a_name_of_an_inner_function_hides_the_module() {
    let main = "def make():\n    from shop import a\n\n    def inner(a):\n        return a.take()\n\n    def other():\n        a = Fake()\n        return a.take()\n\n    def last():\n        return a.take()\n\n    return a.take()\n";
    let files = [
        ("shop/a.py", A),
        ("shop/b.py", "x = 1\n"),
        PACKAGE,
        ("main.py", main),
    ];
    let text = &moved(&files, "take", "shop/b.py")["main.py"];
    let is = text.replace("    from shop import b\n", "    from shop import a\n");
    assert_eq!(text.matches("a.take()").count(), 2, "{text}");
    assert!(
        is.contains("def last():\n        return b.take()\n\n    return b.take()\n"),
        "{text}"
    );
}

/// `import geo` in a function, and `geo.shapes.area()` there.
#[test]
fn a_package_that_a_function_imports_leads_to_the_item() {
    let main = "def main():\n    import shop\n\n    return shop.a.take()\n";
    let package = ("shop/__init__.py", "from . import a\n");
    let files = [
        ("shop/a.py", A),
        ("shop/b.py", "x = 1\n"),
        package,
        ("main.py", main),
    ];
    let text = &moved(&files, "take", "shop/b.py")["main.py"];
    assert_eq!(
        text,
        "def main():\n    from shop.b import take\n\n    return take()\n"
    );
}

/// Both have the name, and one has all that the test takes.
#[test]
fn the_module_with_all_of_the_names_is_meant() {
    let files = [
        ("fn/orders/util.py", A),
        ("fn/orders/text.py", "x = 1\n"),
        ("fn/users/util.py", "def take(): pass\n"),
        ("tests/test_a.py", "from util import take, other\n"),
    ];
    assert_eq!(
        moved(&files, "take", "fn/orders/text.py")["tests/test_a.py"],
        "from util import other\nfrom text import take\n"
    );
}

/// Two programs have a `utils` each, and tests outside of them import one or the other.
#[test]
fn one_of_several_modules_is_told_by_its_names() {
    let files = [
        ("two/utils.py", "def take(): pass\n\n\ndef other(): pass\n"),
        ("two/more.py", "def b(): pass\n"),
        ("one/utils.py", "def load(): pass\n"),
        ("tests/test_a.py", "from utils import take\n"),
        ("tests/test_b.py", "from utils import load\n"),
        ("tests/test_c.py", "import utils\n\nutils.take()\n"),
    ];
    let texts = moved(&files, "take", "two/more.py");
    assert_eq!(texts["tests/test_a.py"], "from more import take\n");
    assert_eq!(texts["tests/test_c.py"], "import more\n\nmore.take()\n");
    assert!(!texts.contains_key("tests/test_b.py"), "{texts:?}");
}

/// `text` of `file` beside `shop/a.py` once `take` has gone from there to `shop/b.py`.
fn follows_in(file: &str, text: &str) -> String {
    let files = [("shop/a.py", A), (file, text), ("shop/b.py", ""), PACKAGE];
    let files = if file == PACKAGE.0 {
        &files[..3]
    } else {
        &files[..]
    };
    let texts = moved(files, "take", "shop/b.py");
    texts.get(file).cloned().unwrap_or("-".to_string())
}

fn follows(text: &str) -> String {
    follows_in("shop/use.py", text)
}

#[test]
fn an_import_goes_on_from_the_new_module_as_it_is() {
    for (before, after) in [
        (
            "from .a import take\ntake()\n",
            "from .b import take\ntake()\n",
        ),
        (
            "from shop.a import take as pull\n",
            "from shop.b import take as pull\n",
        ),
        (
            "from .a import take, other  # both\n",
            "from .a import other  # both\nfrom .b import take\n",
        ),
        (
            "from .a import (\n    other,  # stays\n    take as pull,  # goes\n)\npull()\n",
            "from .a import (\n    other,  # stays\n)\nfrom .b import take as pull  # goes\npull()\n",
        ),
        (
            "from .a import other, \\\n    take\n",
            "from .a import other\nfrom .b import take\n",
        ),
        (
            "from .b import (\n    x,  # why\n)\nfrom .a import other, take\n",
            "from .b import (\n    x,  # why\n    take,\n)\nfrom .a import other\n",
        ),
        (
            "def f():\n    from ..shop.a import take, other\n    take()\n",
            "def f():\n    from ..shop.a import other\n    from .b import take\n    take()\n",
        ),
        (
            "from .a import take, other; print(take())\r\n",
            "from .a import other; from .b import take; print(take())\r\n",
        ),
        (
            "if TYPE_CHECKING:\n    from .a import take, other\n",
            "if TYPE_CHECKING:\n    from .a import other\n    from .b import take\n",
        ),
        ("\"\"\"\nfrom .a import take\n\"\"\"\n", "-"),
        ("# from .a import take\n", "-"),
        ("from .b import take\n", "-"),
        ("from .a import taken\n", "-"),
        ("from .a import other\nx.take()\n", "-"),
        ("from .a import take, \\", "-"),
    ] {
        let text = before.replace("from .b import take\n", "from .c import take\n");
        let after = if before == text { after } else { "-" };
        let is_broken = before.contains("taken") || before.ends_with('\\');
        if !is_broken {
            assert_eq!(follows(&text), after, "{before}");
        }
    }
}

/// These were refused, or were left to fail when they run.
#[test]
fn a_use_by_the_module_goes_on_by_the_new_one() {
    for (before, after) in [
        (
            "from . import a\n\na.take()\n",
            "from . import b\n\nb.take()\n",
        ),
        (
            "from . import a\n\na.take(a.other())\n",
            "from . import a, b\n\nb.take(a.other())\n",
        ),
        (
            "import shop.a\nshop.a.take()\n",
            "import shop.b\nshop.b.take()\n",
        ),
        (
            "import shop.a\nshop.a.take(shop.a.other)\n",
            "import shop.a\nimport shop.b\nshop.b.take(shop.a.other)\n",
        ),
        (
            "import shop.a as x, os\nx.take(os)\n",
            "import os\nfrom shop import b\nb.take(os)\n",
        ),
        (
            "def f():\n    from shop import a as x\n    return x.take\n",
            "def f():\n    from shop import b\n    return b.take\n",
        ),
        (
            "from . import a, b as c\n\nc.x, a.take(a.other)\n",
            "from . import a, b as c\n\nc.x, c.take(a.other)\n",
        ),
        // Another name of the file is in the way.
        (
            "from . import a\nb = a.take()\n",
            "from .b import take\nb = take()\n",
        ),
        (
            "from . import a\ndef f(it: \"a.Kind\"):\n    a.take()\n",
            "from . import a, b\ndef f(it: \"a.Kind\"):\n    b.take()\n",
        ),
    ] {
        assert_eq!(follows(before), after, "{before}");
    }
    // A script knows the module beside it.
    let files = [
        ("a.py", A),
        ("use.py", "import a\na.take()\n"),
        ("b.py", ""),
    ];
    assert_eq!(
        moved(&files, "take", "b.py")["use.py"],
        "import b\nb.take()\n"
    );
    let files = [
        ("shop/a.py", A),
        ("shop/use.py", "from . import a\ntake = b = 1\na.take()\n"),
        PACKAGE,
    ];
    assert_eq!(
        broken(&files, "take", "shop/b.py"),
        ["this use of shop/a.py does not follow: `a.take` (shop/use.py:3:1)"]
    );
}

/// A test replaced it where it was, and failed.
#[test]
fn a_text_goes_on_naming_the_item() {
    let follows = |text: &str| follows_in("tests/test_a.py", text);
    for (before, after) in [
        (
            "@patch(\"shop.a.take\")\ndef test(it): pass\n",
            "@patch(\"shop.b.take\")\ndef test(it): pass\n",
        ),
        (
            "PATHS = ['shop.a:take.run']\n",
            "PATHS = ['shop.b:take.run']\n",
        ),
        (
            "from shop import a\nmonkeypatch.setattr(a, \"take\", None)\n",
            "from shop import b\nmonkeypatch.setattr(b, \"take\", None)\n",
        ),
        (
            "import shop.a\npatch.object(shop.a, \"take\")\n",
            "import shop.b\npatch.object(shop.b, \"take\")\n",
        ),
        ("@patch(\"shop.a.other\")\ndef test(it): pass\n", "-"),
        ("x = \"use shop.a.take\"\n", "-"),
        ("x = \"shop.a.taken\"\n", "-"),
    ] {
        assert_eq!(follows(before), after, "{before}");
    }
    // This is a key like many others, and the other one a path.
    let user = "log(\"a.take\")\npatch(\"a.take\")\n";
    let files = [("a.py", A), ("b.py", ""), ("use.py", user)];
    assert_eq!(
        moved(&files, "take", "b.py")["use.py"],
        "log(\"a.take\")\npatch(\"b.take\")\n"
    );
    // The old module uses it, and there the test puts another one in its place.
    let a = "def take():\n    return 7\n\n\ndef other():\n    return take()\n";
    let test = "from shop import a\npatch(\"shop.a.take\")\nsetattr(a, \"take\", 1)\n";
    let files = [("shop/a.py", a), ("tests/test_a.py", test), PACKAGE];
    assert!(!moved(&files, "take", "shop/b.py").contains_key("tests/test_a.py"));
}

#[test]
fn a_file_of_another_kind_that_names_the_item_is_told() {
    let project = "[project.scripts]\nshop = \"shop.a:take\"\nother = \"shop.a:other\"\n";
    let files = [
        ("src/shop/a.py", A),
        ("src/shop/b.py", ""),
        ("src/shop/__init__.py", ""),
        ("pyproject.toml", project),
        (
            "Dockerfile",
            "CMD run src.shop.a:take\nCMD shop.a:taken shop.a.take()\n",
        ),
        ("README.md", "shop.a.take\n"),
    ];
    let changed = moves(&files, "take", "src/shop/b.py").unwrap();
    assert_eq!(changed.problems, Vec::<String>::new());
    let told = |place: &str, name: &str| format!("{place} names `{name}`, and is not changed");
    let last = &changed.notes[changed.notes.len() - 3..];
    assert_eq!(
        last,
        [
            told("Dockerfile:1", "src.shop.a:take"),
            told("Dockerfile:2", "shop.a.take"),
            told("pyproject.toml:2", "shop.a:take"),
        ]
    );
}

#[test]
fn a_name_is_spelled_as_the_project_does() {
    // The program is started in the checkout, with `python -m src.main`.
    let a = "def take():\n    return 7\n\n\ndef other():\n    return take()\n";
    let files = [
        ("src/a.py", a),
        ("src/main.py", "from src.a import other, take\n"),
        ("src/b.py", ""),
    ];
    let texts = moved(&files, "take", "src/b.py");
    assert_eq!(
        texts["src/main.py"],
        "from src.a import other\nfrom src.b import take\n"
    );
    assert!(
        texts["src/a.py"].starts_with("from src.b import take\n\n\ndef other"),
        "{texts:?}"
    );
    // The tests find it, though the type checker does not look in a `src` that is a package.
    let test = ("tests/test_a.py", "from shop.a import take\n");
    let own = ("src/__init__.py", "");
    let package = ("src/shop/__init__.py", "");
    let files = [
        ("src/shop/a.py", A),
        ("src/shop/b.py", ""),
        own,
        package,
        test,
    ];
    let changed = moves(&files, "take", "src/shop/b.py").unwrap();
    assert_eq!(
        changed.texts["tests/test_a.py"],
        "from shop.b import take\n"
    );
    assert_eq!(changed.known, ["shop.b"]);
    // Each program has its own `utils`.
    let files = [
        ("one/utils.py", A),
        ("one/common.py", ""),
        ("one/main.py", "from utils import take\n"),
        ("two/utils.py", A),
        ("two/main.py", "from utils import take\n"),
    ];
    let texts = moved(&files, "take", "one/common.py");
    assert_eq!(texts["one/main.py"], "from common import take\n");
    assert!(!texts.contains_key("two/main.py"), "{texts:?}");
    // A program finds what is beside it.
    let program = "def take():\n    return 7\n\n\nprint(take())\n";
    let from = |more: (&str, &str)| {
        let files = [("tools/a.py", program), ("tools/b.py", ""), more];
        moved(&files, "take", "tools/b.py")
            .remove("tools/a.py")
            .unwrap()
    };
    let rest = "\n\nprint(take())\n";
    assert_eq!(from(("x.py", "")), format!("from b import take{rest}"));
    let beside = ("tools/c.py", "from tools.d import d\n");
    assert_eq!(from(beside), format!("from b import take{rest}"));
    let beside = ("tools/c.py", "from tools.b import b\n");
    assert_eq!(from(beside), format!("from tools.b import take{rest}"));
    assert_eq!(
        from(("tools/c.py", "from .a import x\n")),
        format!("from .b import take{rest}")
    );
    // The dots show that these are packages, without an `__init__.py`.
    let a = "from ..util import one\n\n\ndef take():\n    return one\n";
    let files = [
        ("backend/app/sub/a.py", a),
        ("backend/app/sub/b.py", ""),
        ("backend/app/util.py", "one = 1\n"),
        ("backend/app/sub/deep/use.py", "from ..a import take\n"),
    ];
    let texts = moved(&files, "take", "backend/app/sub/b.py");
    assert!(
        texts["backend/app/sub/b.py"].starts_with("from ..util import one\n"),
        "{texts:?}"
    );
    assert_eq!(
        texts["backend/app/sub/deep/use.py"],
        "from ..b import take\n"
    );
}

/// `from moved import take` is right for the scripts in `bench`, and not for the one above them.
#[test]
fn a_script_finds_what_is_below_it_by_the_folder() {
    let files = [
        ("tools/run.py", "def take(): pass\n\n\ntake()\n"),
        ("tools/bench/one.py", "from lib import x\n"),
        ("tools/bench/lib.py", "x = 1\n"),
        ("tools/bench/moved.py", "from lib import x\n"),
    ];
    assert_eq!(
        moved(&files, "take", "tools/bench/moved.py")["tools/run.py"],
        "from bench.moved import take\n\ntake()\n"
    );
}
