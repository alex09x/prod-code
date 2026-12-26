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
use crate::diagnostics::parse::parse_items;
use prod_code_testkit::Workspace;
use serde_json::json;

fn pairs(files: &[(&str, &str)]) -> Vec<(PathBuf, PathBuf)> {
    files
        .iter()
        .map(|(to, from)| (to.into(), from.into()))
        .collect()
}

fn edits(texts: &[(&str, &str)]) -> Vec<(PathBuf, String)> {
    texts
        .iter()
        .map(|(file, text)| (file.into(), text.to_string()))
        .collect()
}

/// The messages that stay against `file`.
fn left_of(moved: &Moved, root: &Path, file: &str, messages: &[&str]) -> Vec<String> {
    let place = json!({ "line": 0, "character": 0 });
    let item = |message: &&str| json!({ "message": message, "severity": 1, "range": { "start": place, "end": place } });
    let items: Vec<_> = messages.iter().map(item).collect();
    let mut report = parse_items(file, &json!({ "kind": "full", "items": items }));
    moved.set_aside_reads(root, Path::new(file), &mut report);
    assert_eq!(report.errors, report.items.len());
    report.items.into_iter().map(|item| item.message).collect()
}

/// At the new place of a folder there is nothing yet, and no path goes through it. An unread file
/// had the rename refused, kept the errors of a late pass back, and left other crates with the
/// library of before.
#[test]
fn what_a_moved_file_takes_in_is_read_from_where_it_is() {
    let ws = Workspace::new(&[
        ("app/Cargo.toml", "[package]\nname = \"app\"\n"),
        ("app/src/shapes/mod.rs", ""),
        ("app/src/shapes/help.txt", ""),
        ("app/src/outer.rs", ""),
        ("docs/about.md", ""),
    ]);
    let root = ws.root();
    let text = "mod round;\n#[path = \"../outer.rs\"]\nmod outer;\n\
                const A: &str = include_str!(\"help.txt\");\n\
                const B: &str = include_str!(\"../../../docs/about.md\");\n\
                const C: &str = concat!(include_str!(\"none.txt\"), \"é\");\n\
                const D: &str = include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/src/\", \"shapes/help.txt\",));\n\
                const E: &str = include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/src/forms/help.txt\"));\n\
                include!(\"round.rs\");\n";
    let file = "app/src/forms/mod.rs";
    let texts = edits(&[(file, text), ("app/src/forms/round.rs", "")]);
    let files = pairs(&[
        (file, "app/src/shapes/mod.rs"),
        ("app/src/forms/round.rs", "app/src/shapes/round.rs"),
        ("app/src/forms/help.txt", "app/src/shapes/help.txt"),
    ]);
    let moved = Moved::new(&root, &texts, &files).expect("Rust code moves");
    let checked = moved.for_the_check(&root, Path::new(file), text).unwrap();
    let help = "concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/src/shapes/help.txt\")";
    let about = "concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/../docs/about.md\")";
    let wanted = text
        .replace(
            "include_str!(\"help.txt\")",
            &format!("include_str!({help})"),
        )
        .replace("\"../../../docs/about.md\"", about)
        .replace(
            "concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/src/forms/help.txt\")",
            help,
        );
    assert_eq!(
        checked, wanted,
        "that by its old place is for the look below"
    );
    let outer = root.canonicalize().unwrap().join("app/src/outer.rs");
    assert_eq!(moved.taken_in(), [(outer, "\n".to_string())]);
    // One that stays where it is, and one with nothing of the kind.
    let library = Path::new("app/src/lib.rs");
    assert_eq!(moved.for_the_check(&root, library, text), None);
    assert_eq!(
        moved.for_the_check(&root, Path::new(file), "mod round;\n"),
        None
    );

    // Another package that has the file too looks in its own folder.
    let none = "couldn't read `app/src/forms/none.txt`: No such file or directory";
    let messages = [
        "couldn't read `/srv/w--1f/tool/src/shapes/help.txt`: No such file or directory (os error 2)",
        none,
        "mismatched types",
    ];
    assert_eq!(
        left_of(&moved, &root, file, &messages),
        [none, "mismatched types"]
    );
    assert_eq!(
        left_of(&moved, &root, "app/src/lib.rs", &messages[..1]).len(),
        1
    );

    // Without an `include!` the compiler goes no further.
    let why = |message: &str| {
        let place = json!({ "line": 0, "character": 0 });
        let item = json!({ "message": message, "severity": 1,
            "range": { "start": place, "end": place } });
        let report = parse_items(file, &json!({ "kind": "full", "items": [item] }));
        moved.why_unchecked(&root, Path::new(file), &report)
    };
    let stopped = why("couldn't find file `app/src/forms/help.txt`").unwrap();
    assert!(
        stopped.starts_with("app/src/forms/mod.rs takes in app/src/forms/help.txt, which is not"),
        "{stopped}"
    );
    assert_eq!(why("couldn't find file `app/src/forms/none.txt`"), None);

    assert!(Moved::new(&root, &texts, &pairs(&[("b.toml", "a.toml")])).is_none());
}

/// The compiler finds the old places as long as nothing is written. The rename passed, and a test
/// that takes a file of the module in by its path did not compile any more.
#[test]
fn whoever_leads_to_an_old_place_is_named() {
    let ws = Workspace::new(&[
        ("src/lib.rs", "mod shapes;\n"),
        (
            "src/shapes.rs",
            "mod round;\nconst HELP: &str = include_str!(\"shapes/help.txt\");\n",
        ),
        ("src/shapes/round.rs", "mod inner {\n    mod deep;\n}\n"),
        (
            "src/shapes/round/inner/deep.rs",
            "const RAW: &[u8] = include_bytes!(\"../../../help.txt\");\n",
        ),
        ("src/shapes/help.txt", ""),
        (
            "src/other.rs",
            "// shapes\nconst NONE: &str = include_str!(\"shapes/none.txt\");\n",
        ),
        (
            "tests/api.rs",
            "mod shapes {}\n\n/// Its own tests.\n#[path = \"../src/shapes/round.rs\"]\nmod unit;\n\
             fn f() {\n    check(concat!(\"a\", include_str!(\"../src/shapes/help.txt\")));\n}\n",
        ),
        (
            "benches/speed.rs",
            "#[cfg_attr(unix, path = \"../src/shapes/round.rs\")]\nmod unit;\n",
        ),
    ]);
    let root = ws.root();
    let texts = edits(&[
        ("src/lib.rs", "mod forms;\n"),
        (
            "src/forms.rs",
            "mod round;\nconst HELP: &str = include_str!(\"shapes/help.txt\");\n",
        ),
        ("src/forms/round.rs", "mod inner {\n    mod deep;\n}\n"),
    ]);
    let files = pairs(&[
        ("src/forms.rs", "src/shapes.rs"),
        ("src/forms/round.rs", "src/shapes/round.rs"),
        (
            "src/forms/round/inner/deep.rs",
            "src/shapes/round/inner/deep.rs",
        ),
        ("src/forms/help.txt", "src/shapes/help.txt"),
    ]);
    let named = |texts: &[(PathBuf, String)], files: &[(PathBuf, PathBuf)]| {
        let reports = Moved::new(&root, texts, files).unwrap().left_behind();
        let named = reports.iter().flat_map(|report| {
            assert_eq!(report.errors, report.items.len());
            let line =
                |item: &DocDiagnostic| format!("{}:{}: {}", report.file, item.line, item.message);
            report.items.iter().map(line)
        });
        named.collect::<Vec<_>>()
    };
    assert_eq!(
        named(&texts, &files),
        [
            "benches/speed.rs:2: `#[path = \"../src/shapes/round.rs\"] mod unit;` leads to \
             src/shapes/round.rs, which moves to src/forms/round.rs",
            "src/forms.rs:2: `include_str!(\"shapes/help.txt\")` leads to src/shapes/help.txt, \
             which moves to src/forms/help.txt",
            "tests/api.rs:5: `#[path = \"../src/shapes/round.rs\"] mod unit;` leads to \
             src/shapes/round.rs, which moves to src/forms/round.rs",
            "tests/api.rs:7: `include_str!(\"../src/shapes/help.txt\")` leads to \
             src/shapes/help.txt, which moves to src/forms/help.txt",
        ]
    );
}

/// The look went by the first name that changes in a path. A file beside the module that moves away
/// has not that one, and a path from the package was not followed.
#[test]
fn whoever_is_beside_a_moved_module_is_named_too() {
    let ws = Workspace::new(&[
        ("Cargo.toml", "[package]\nname = \"app\"\n"),
        (
            "src/lib.rs",
            "mod alpha;\nmod gamma;\nmod os {\n    mod unix;\n}\n",
        ),
        ("src/main.rs", "mod os {\n    mod unix;\n}\n"),
        ("src/os/unix.rs", ""),
        ("src/alpha/mod.rs", "mod beta;\nmod report;\n"),
        (
            "src/alpha/report.rs",
            "const HELP: &str = include_str!(\"beta/help.txt\");\n",
        ),
        ("src/alpha/beta/mod.rs", ""),
        ("src/alpha/beta/help.txt", ""),
        (
            "tests/api.rs",
            "const HELP: &str =\n    include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/src/alpha/beta/help.txt\"));\n",
        ),
    ]);
    let texts = edits(&[
        ("src/alpha/mod.rs", "mod report;\n"),
        ("src/gamma/beta/mod.rs", ""),
        (
            "src/lib.rs",
            "mod alpha;\nmod gamma;\nmod system {\n    mod unix;\n}\n",
        ),
        ("src/system/unix.rs", ""),
    ]);
    let files = pairs(&[
        ("src/gamma/beta/mod.rs", "src/alpha/beta/mod.rs"),
        ("src/gamma/beta/help.txt", "src/alpha/beta/help.txt"),
        ("src/system/unix.rs", "src/os/unix.rs"),
    ]);
    let reports = Moved::new(&ws.root(), &texts, &files)
        .unwrap()
        .left_behind();
    let named = |report: &DiagnosticsReport| (report.file.clone(), report.items[0].line);
    let named: Vec<_> = reports.iter().map(named).collect();
    let place = |file: &str, line: u32| (file.to_string(), line);
    let wanted = [
        place("src/alpha/report.rs", 1),
        place("src/main.rs", 2),
        place("tests/api.rs", 2),
    ];
    assert_eq!(named, wanted);
}

/// Two tests share a module, and the analyzer renames it in the one that it was asked in.
#[test]
fn a_module_that_two_crates_declare_leaves_the_other_one_behind() {
    let ws = Workspace::new(&[
        ("tests/a.rs", "mod common;\n"),
        ("tests/b.rs", "#[macro_use]\nmod common;\n"),
        ("tests/common/mod.rs", "mod more;\n"),
        ("tests/common/more.rs", ""),
    ]);
    let texts = edits(&[
        ("tests/a.rs", "mod shared;\n"),
        ("tests/shared/mod.rs", "mod more;\n"),
        ("tests/shared/more.rs", ""),
    ]);
    let files = pairs(&[
        ("tests/shared/mod.rs", "tests/common/mod.rs"),
        ("tests/shared/more.rs", "tests/common/more.rs"),
    ]);
    let reports = Moved::new(&ws.root(), &texts, &files)
        .unwrap()
        .left_behind();
    let [report] = &reports[..] else {
        panic!("{reports:?}");
    };
    assert_eq!(
        (report.file.as_str(), report.items[0].line),
        ("tests/b.rs", 2)
    );
    let said = "`mod common;` leads to tests/common/mod.rs, which moves to tests/shared/mod.rs";
    assert_eq!(report.items[0].message, said);
}
