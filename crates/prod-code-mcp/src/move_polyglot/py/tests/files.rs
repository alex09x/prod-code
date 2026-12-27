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
use crate::move_polyglot::py::sources::sources;
use prod_code_testkit::Workspace;

fn checkout() -> Workspace {
    Workspace::new(&[
        ("src/shop/__init__.py", ""),
        ("src/shop/a.py", ""),
        ("src/shop/b.py", ""),
        ("src/shop/util/__init__.py", ""),
        ("src/shop/util/c.py", ""),
        ("src/shop/types.pyi", ""),
        ("one/utils.py", ""),
        ("one/main.py", ""),
        ("two/utils.py", ""),
        ("two/main.py", ""),
        ("backend/app/sub/a.py", ""),
        ("backend/app/sub/b.py", ""),
        ("backend/app/util.py", ""),
        ("tests/test_a.py", ""),
        ("lib/__init__.py", ""),
        ("lib/tools/__init__.py", ""),
        ("lib/tools/a.py", ""),
        ("lib/tools/b.py", ""),
        ("lib/tools/json.py", ""),
        ("my-tools/run/a.py", ""),
        ("venv/pyvenv.cfg", ""),
        ("venv/lib/x.py", ""),
        ("a.py", ""),
    ])
}

fn files(ws: &Workspace) -> Files {
    Files::new(&ws.root(), sources(&ws.root()).scripts)
}

#[test]
fn an_import_leads_to_the_module_that_python_finds() {
    let ws = checkout();
    let files = files(&ws);
    assert!(!files.has(&ws.path("venv/lib/x.py")));
    let found = |from: &str, written: &str| {
        let found = files.find(&ws.path(from), written)?;
        let (path, end) = match &found {
            Found::File(file) => (file, ""),
            Found::Folder(folder) => (folder, "/"),
        };
        let path = path.strip_prefix(ws.root()).unwrap().to_string_lossy();
        Some(path.replace('\\', "/") + end)
    };
    for (from, written, file) in [
        ("src/shop/a.py", ".b", Some("src/shop/b.py")),
        ("src/shop/a.py", ".", Some("src/shop/__init__.py")),
        (
            "src/shop/__init__.py",
            ".util",
            Some("src/shop/util/__init__.py"),
        ),
        ("src/shop/util/c.py", "..a", Some("src/shop/a.py")),
        ("src/shop/util/c.py", "shop.a", Some("src/shop/a.py")),
        ("src/shop/util/c.py", "a", Some("a.py")),
        // The only one of the name, but one of the package itself comes first.
        ("one/main.py", "util", Some("backend/app/util.py")),
        ("one/main.py", "app.util", Some("backend/app/util.py")),
        ("src/shop/a.py", "util", Some("src/shop/util/__init__.py")),
        ("src/shop/a.py", ".types", Some("src/shop/types.pyi")),
        ("tests/test_a.py", "shop.util.c", Some("src/shop/util/c.py")),
        ("tests/test_a.py", "src.shop.a", Some("src/shop/a.py")),
        ("tests/test_a.py", "app.sub.a", Some("backend/app/sub/a.py")),
        ("tests/test_a.py", "app.sub", Some("backend/app/sub/")),
        ("one/main.py", "utils", Some("one/utils.py")),
        ("two/main.py", "utils", Some("two/utils.py")),
        // An `__init__.py` in the folder that Python searches.
        ("lib/tools/a.py", "tools.b", Some("lib/tools/b.py")),
        ("lib/tools/a.py", "b", Some("lib/tools/b.py")),
        ("lib/tools/a.py", "json", None),
        // A module does not import itself: it is another one, or one that is installed.
        ("src/shop/a.py", "a", Some("a.py")),
        ("backend/app/util.py", "util", None),
        // Either can be meant.
        ("tests/test_a.py", "utils", None),
        ("tests/test_a.py", "os.path", None),
    ] {
        assert_eq!(found(from, written).as_deref(), file, "{written} in {from}");
    }
}

#[test]
fn a_module_gets_a_name_like_that_of_another_one() {
    let ws = checkout();
    let files = files(&ws);
    for (from, to, like, name) in [
        ("src/shop/__init__.py", "src/shop/b.py", ".a", ".b"),
        ("src/shop/util/c.py", "src/shop/b.py", "..a", "..b"),
        (
            "src/shop/util/c.py",
            "src/shop/util/__init__.py",
            "..a",
            ".",
        ),
        ("src/shop/a.py", "src/shop/util/c.py", ".b", ".util.c"),
        ("tests/test_a.py", "src/shop/b.py", "shop.a", "shop.b"),
        (
            "tests/test_a.py",
            "src/shop/b.py",
            "src.shop.a",
            "src.shop.b",
        ),
        ("one/main.py", "one/more.py", "utils", "more"),
        // It is a package for whoever wrote these dots.
        (
            "backend/app/sub/a.py",
            "backend/app/util.py",
            "..other",
            "..util",
        ),
        (
            "backend/app/sub/a.py",
            "backend/app/util.py",
            ".b",
            "backend.app.util",
        ),
        // The dots do not lead out of the package.
        ("src/shop/a.py", "one/utils.py", ".b", "one.utils"),
        ("tests/test_a.py", "a.py", "shop.a", "a"),
    ] {
        let named = {
            let from = ws.path(from);
            files.named_like(&from, &module_path(&ws.path(to)), (&from, like))
        };
        assert_eq!(named, name, "{to} in {from}");
    }
    for (file, name) in [
        ("src/shop/a.py", "shop.a"),
        ("src/shop/__init__.py", "shop"),
        ("src/one.py", "one"),
        ("one/utils.py", "one.utils"),
        ("src.py", "src"),
        // No import can name the folder.
        ("my-tools/run/a.py", "run.a"),
    ] {
        assert_eq!(files.name(&module_path(&ws.path(file))), name, "{file}");
    }
}
