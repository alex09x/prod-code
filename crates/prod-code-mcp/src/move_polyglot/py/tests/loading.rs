/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::*;
use crate::move_polyglot::py::files::Files;
use crate::move_polyglot::py::sources::sources;
use prod_code_testkit::Workspace;

/// What stops Python at the first of `files`: the file, the name, and where that is to come from.
fn stops(files: &[(&str, &str)], is_program: bool) -> Option<(String, String, Option<String>)> {
    let ws = Workspace::new(files);
    let all = Files::new(&ws.root(), sources(&ws.root()).scripts);
    let view = View::new(&all, BTreeMap::new());
    let failures = failures(&view, &ws.path(files[0].0), is_program);
    let failure = failures.into_iter().next()?;
    let called = |file: &Path| {
        let file = file.strip_prefix(ws.root()).unwrap().to_string_lossy();
        file.replace('\\', "/")
    };
    let from = failure.from.as_deref().map(called);
    Some((called(&failure.file), failure.name, from))
}

fn told(file: &str, name: &str, from: &str) -> Option<(String, String, Option<String>)> {
    let from = (!from.is_empty()).then(|| from.to_string());
    Some((file.to_string(), name.to_string(), from))
}

#[test]
fn a_module_that_is_half_there_has_only_half_of_its_names() {
    let a = "from shop.b import take\ndef other(): pass\n";
    let b = "from shop.a import other\ndef take(): pass\n";
    let files = [("shop/a.py", a), ("shop/b.py", b), ("shop/__init__.py", "")];
    assert_eq!(
        stops(&files, false),
        told("shop/b.py", "other", "shop/a.py")
    );
    // It takes the module, and the name only when it needs it.
    let b = "from . import a\nimport shop.a\ndef take(): return a.other(), shop.a.other()\n";
    let files = [("shop/a.py", a), ("shop/b.py", b), ("shop/__init__.py", "")];
    assert_eq!(stops(&files, false), None);
    // The package runs before its modules.
    let package = "from .b import take\nVERSION = 1\n";
    let b = "from . import VERSION\ndef take(): pass\n";
    let files = [("shop/b.py", b), ("shop/__init__.py", package)];
    assert_eq!(
        stops(&files, false),
        told("shop/b.py", "VERSION", "shop/__init__.py")
    );
    let late = "VERSION = 1\nfrom .b import take\n";
    assert_eq!(stops(&[files[0], ("shop/__init__.py", late)], false), None);
}

#[test]
fn code_runs_from_the_top_to_the_end() {
    let stops = |text: &str, is_program: bool| {
        let stopped = stops(&[("a.py", text)], is_program);
        stopped.map(|(_, name, _)| name).unwrap_or("-".to_string())
    };
    for (text, name) in [
        ("x = take()\ndef take(): pass\n", "take"),
        (
            "def table(): return take()\nx = table()\ndef take(): pass\n",
            "take",
        ),
        (
            "class A:\n    def __init__(self): take()\nA()\ndef take(): pass\n",
            "take",
        ),
        ("@take\ndef f(): pass\ndef take(f): pass\n", "take"),
        ("def f(x=LIMIT): pass\nLIMIT = 1\n", "LIMIT"),
        ("def f(x: A): pass\nclass A: pass\n", "A"),
        ("class B(A): pass\nclass A: pass\n", "A"),
        (
            "from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    from x import A\ny = A\n",
            "A",
        ),
        // These come in time.
        ("def f(): return take()\ndef take(): pass\nf()\n", "-"),
        ("def f(x: \"A\") -> \"A\": pass\nclass A: pass\n", "-"),
        (
            "from __future__ import annotations\ndef f(x: A): pass\nclass A: pass\n",
            "-",
        ),
        (
            "str = str\ndef f(): return later\ndef g(): return f\nlater = g()\n",
            "-",
        ),
        ("from os.path import *\nx = join(sep)\n", "-"),
        (
            "x = [y for y in range(3)]\nwith open(\"f\") as g:\n    h = g\nh\n",
            "-",
        ),
        ("for i in range(2):\n    j = i\nprint(j)\n", "-"),
    ] {
        assert_eq!(stops(text, false), name, "{text}");
    }
    let main = "def main(): take()\nif __name__ == \"__main__\":\n    main()\ndef take(): pass\n";
    assert_eq!(stops(main, false), "-");
    assert_eq!(stops(main, true), "take");
}

#[test]
fn a_star_brings_what_is_shown() {
    let of = |a: &str| {
        let user = "from a import *\nx = take\n";
        stops(&[("use.py", user), ("a.py", a)], false)
    };
    assert_eq!(of("take = 1\n"), None);
    assert_eq!(of("take = 1\n__all__ = [\"take\"]\n"), None);
    assert_eq!(of("__all__ = [\"take\"]\n"), told("use.py", "take", "a.py"));
    assert_eq!(of("from x import *\n"), None);
}

/// "partially initialized module 'shop.a' has no attribute 'Base'"
#[test]
fn a_module_that_is_half_there_is_known_in_every_way() {
    let is_told = told("shop/b.py", "Base", "shop/a.py");
    let of = |a: &str, b: &str| {
        let files = [("shop/a.py", a), ("shop/b.py", b), ("shop/__init__.py", "")];
        stops(&files, false)
    };
    let a = "from . import b\nclass Base: pass\n";
    for (b, stopped) in [
        ("from . import a\nclass B(a.Base): pass\n", &is_told),
        ("import shop.a\nclass B(shop.a.Base): pass\n", &is_told),
        ("import shop.a as c\nx = c.Base()\n", &is_told),
        ("from .a import *\nclass B(Base): pass\n", &is_told),
        ("from .a import *\ndef f(): return Base\n", &is_told),
        ("from . import a\ndef f(): return a.Base\nf()\n", &is_told),
        ("def f():\n    from .a import Base\nf()\n", &is_told),
        (
            "class C:\n    def __init__(self):\n        from .a import Base\nC()\n",
            &is_told,
        ),
        // `Base` would be nothing without a word.
        (
            "try:\n    from .a import Base\nexcept ImportError:\n    Base = None\n",
            &is_told,
        ),
        // These need it later.
        ("from . import a\ndef f(): return a.Base\n", &None),
        ("def f():\n    from .a import Base\n", &None),
        (
            "from __future__ import annotations\nfrom . import a\ndef f(x: a.Base): pass\n",
            &None,
        ),
        (
            "from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    from .a import Base\n",
            &None,
        ),
    ] {
        assert_eq!(&of(a, b), stopped, "{b}");
    }
    // It can make any name but those that it has itself.
    let a = format!("{a}def __getattr__(name): pass\n");
    assert_eq!(of(&a, "from .a import anything\n"), None);
    assert_eq!(of(&a, "from .a import Base\n"), is_told);
}
