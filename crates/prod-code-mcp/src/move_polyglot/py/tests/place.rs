/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Where an import goes in a file.

use super::*;
use crate::move_polyglot::imports::insert_or_merge_py_import;

/// `take,  # noqa: F401` lost its comment, and the linter found an import that nobody uses.
#[test]
fn a_comment_goes_along_with_its_name() {
    for (before, after) in [
        (
            "from .a import (\n    take,  # noqa: F401\n    other,\n)\n",
            "from .a import (\n    other,\n)\nfrom .b import take  # noqa: F401\n",
        ),
        (
            "from .a import (  # noqa: F401\n    take,\n    other,\n)\n",
            "from .a import (  # noqa: F401\n    other,\n)\nfrom .b import take  # noqa: F401\n",
        ),
        (
            "from .a import (  # noqa\n    take,  # one\n    other,\n)\n",
            "from .a import (  # noqa\n    other,\n)\nfrom .b import take  # one  # noqa\n",
        ),
        (
            "from .a import (\n    take,  # one\n    other,\n)\nfrom .b import (\n    b,  # two\n)\n",
            "from .a import (\n    other,\n)\nfrom .b import (\n    b,  # two\n    take,  # one\n)\n",
        ),
        // Code behind it would be a part of the comment.
        (
            "from .a import (\n    take,  # one\n    other,\n); x = 1\n",
            "from .a import (\n    other,\n); from .b import take; x = 1\n",
        ),
        (
            "from .a import (\n    take,  # one\n    other,\n)\nfrom .b import b\n",
            "from .a import (\n    other,\n)\nfrom .b import b, take\n",
        ),
    ] {
        let b = ("shop/b.py", "def b():\n    return 2\n");
        let files = [("shop/a.py", A), b, ("shop/__init__.py", before)];
        assert_eq!(
            moved(&files, "take", "shop/b.py")["shop/__init__.py"],
            after
        );
    }
}

#[test]
fn an_import_goes_where_python_can_run_it() {
    let nl = "from pkg.m import f\n";
    for (before, after) in [
        ("from pkg.m import a\r\nx = 1\r\n", "from pkg.m import a, f\r\nx = 1\r\n".to_string()),
        ("# coding: utf-8\r\nx = 1\r\n", "# coding: utf-8\r\nfrom pkg.m import f\r\n\r\nx = 1\r\n".to_string()),
        ("\"doc\"; value = f()\n", "\"doc\"; from pkg.m import f; value = f()\n".to_string()),
        (
            "\"doc\"; from __future__ import annotations; value = f()\n",
            "\"doc\"; from __future__ import annotations; from pkg.m import f; value = f()\n".to_string(),
        ),
        (
            "from __future__ import annotations; from\t__future__ import division; value = f()\n",
            "from __future__ import annotations; from\t__future__ import division; from pkg.m import f; value = f()\n"
                .to_string(),
        ),
        (
            "from \\\n    __future__ import annotations\nx = 1\n",
            format!("from \\\n    __future__ import annotations\n\n{nl}x = 1\n"),
        ),
        ("\"module \" \\\n\"doc\"\nx = 1\n", format!("\"module \" \\\n\"doc\"\n\n{nl}\nx = 1\n")),
        ("# coding: latin-1\nx = 1\n", format!("# coding: latin-1\n{nl}\nx = 1\n")),
        ("from __future__ import annotations", format!("from __future__ import annotations\n\n{}", nl.trim_end())),
        (
            "# coding: utf-8\n\"a\\\"b\" # doc\nx = 1\n",
            format!("# coding: utf-8\n\"a\\\"b\" # doc\n\n{nl}\nx = 1\n"),
        ),
        (
            "r\"\"\"Example:\nfrom __future__ import annotations\n\"\"\"\nx = 1\n",
            format!("r\"\"\"Example:\nfrom __future__ import annotations\n\"\"\"\n\n{nl}\nx = 1\n"),
        ),
        ("(\"module \"\n \"documentation\")\nx = 1\n", format!("(\"module \"\n \"documentation\")\n\n{nl}\nx = 1\n")),
        ("(\"doc\")\n\n\ndef g(): pass\n", format!("(\"doc\")\n\n{nl}\n\ndef g(): pass\n")),
        ("from\t__future__\timport\tannotations\nx = 1\n", format!("from\t__future__\timport\tannotations\n\n{nl}x = 1\n")),
        (
            "from pkg.m import (\n    a,\n)\nx = 1\n",
            "from pkg.m import (\n    a,\n    f,\n)\nx = 1\n".to_string(),
        ),
        ("x = 1\n", format!("{nl}\nx = 1\n")),
        ("#!/usr/bin/python\nx=1", format!("#!/usr/bin/python\n{nl}\nx=1")),
        ("from pkg.mod import a\n", format!("from pkg.mod import a\n{nl}")),
        ("def g(): pass\n", format!("{nl}\n\ndef g(): pass\n")),
        ("", nl.to_string()),
    ] {
        assert_eq!(insert_or_merge_py_import(before, "f", "pkg.m"), (after, true), "{before}");
    }
    let there = "from pkg.m import f\n";
    assert_eq!(
        insert_or_merge_py_import(there, "f", "pkg.m"),
        (there.to_string(), false)
    );
}

/// Many projects keep the imports of Python, of packages and of their own apart.
#[test]
fn an_import_goes_to_its_group() {
    let a = "import os\nimport requests\n\nfrom .c import x\n\n\ndef take():\n    return USED\n";
    let gets = |used: &str, b: &str| {
        let a = a.replace("USED", used);
        let c = ("shop/c.py", "x = 1\n");
        let files = [("shop/a.py", a.as_str()), ("shop/b.py", b), c, PACKAGE];
        let text = moved(&files, "take", "shop/b.py")
            .remove("shop/b.py")
            .unwrap();
        text.split("\n\n\n").next().unwrap().to_string()
    };
    let b =
        "\"\"\"Text.\"\"\"\n\nimport json\n\nimport click\n\nfrom .d import y\n\n\ndef b(): pass\n";
    let head = "\"\"\"Text.\"\"\"\n\nimport json";
    assert_eq!(
        gets("os", b),
        format!("{head}\nimport os\n\nimport click\n\nfrom .d import y")
    );
    assert_eq!(
        gets("requests", b),
        format!("{head}\n\nimport click\nimport requests\n\nfrom .d import y")
    );
    assert_eq!(
        gets("x", b),
        format!("{head}\n\nimport click\n\nfrom .d import y\nfrom .c import x")
    );
    // One that is not there yet gets its place between the others.
    let b = "import json\n\nfrom .d import y\n\n\ndef b(): pass\n";
    assert_eq!(
        gets("requests", b),
        "import json\n\nimport requests\n\nfrom .d import y"
    );
    // What prepares the search for the own modules stays in front of them.
    let b = "import sys\n\nsys.path.insert(0, \"lib\")\n\n\ndef b(): pass\n";
    assert_eq!(
        gets("x", b),
        "import sys\n\nsys.path.insert(0, \"lib\")\n\nfrom .c import x"
    );
    assert!(gets("os", b).starts_with("import sys\nimport os\n\nsys.path"));
    // A setting that is only read prepares nothing.
    let b = "import os\n\nfrom .d import y\n\nAGENT = os.environ.get(\"AGENT\", y)\n\n\ndef b(): pass\n";
    let text = gets("x", b);
    assert!(
        text.starts_with("import os\n\nfrom .d import y\nfrom .c import x\n\nAGENT"),
        "{text}"
    );
}

#[test]
fn an_import_joins_the_ones_at_the_top() {
    let a = "from .c import x\n\n\ndef take():\n    return x\n";
    let item = "def take():\n    return x\n";
    for (before, after) in [
        ("from .c import y\n", "from .c import y, x\n"),
        ("from .c import x\n", "from .c import x\n"),
        (
            "import os\n\nz = 1\n",
            "import os\n\nfrom .c import x\n\nz = 1\n",
        ),
        (
            "\"\"\"Of b.\"\"\"\n\nz = 1\n",
            "\"\"\"Of b.\"\"\"\n\nfrom .c import x\n\nz = 1\n",
        ),
        ("# On z.\nz = 1\n", "from .c import x\n\n# On z.\nz = 1\n"),
        (
            "#!/usr/bin/env python\n# On z.\nz = 1\n",
            "#!/usr/bin/env python\nfrom .c import x\n\n# On z.\nz = 1\n",
        ),
        // One that is only there for the annotations, or later, is no help.
        (
            "from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    from .c import x\n",
            "from typing import TYPE_CHECKING\n\nfrom .c import x\nif TYPE_CHECKING:\n    from .c import x\n",
        ),
        (
            "def f():\n    from .c import y\n",
            "from .c import x\n\n\ndef f():\n    from .c import y\n",
        ),
    ] {
        assert_eq!(gets(a, before), format!("{after}\n\n{item}"), "{before}");
    }
}
