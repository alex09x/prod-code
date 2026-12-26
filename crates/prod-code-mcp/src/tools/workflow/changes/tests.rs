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
use serde_json::json;
use std::fs;

pub(super) fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    dir
}

pub(super) fn plan(root: &Path, args: Value) -> Result<Preview> {
    preview(root, &serde_json::from_value(args)?)
}

/// Previews, sends the prepared files through JSON as a client does, and applies them.
pub(super) fn run(root: &Path, args: Value) -> Result<Vec<String>> {
    let files = serde_json::to_value(plan(root, args)?.files)?;
    let changes = recheck(root, &serde_json::from_value::<Vec<PreparedFile>>(files)?)?;
    let touched = write(root, &changes);
    crate::sync::clear_sync_cache(&root.canonicalize()?);
    touched
}

pub(super) fn text(root: &Path, path: &str) -> String {
    fs::read_to_string(root.join(path)).unwrap()
}

pub(super) fn refusal(root: &Path, args: Value) -> String {
    format!("{:#}", plan(root, args).unwrap_err())
}

/// `fn platform` beside `mod platform`: what a module can take as well names both of them. It was
/// written into the body of the function.
#[tokio::test]
async fn an_edit_that_can_be_for_a_module_does_not_take_the_function_of_its_name() {
    use prod_code_testkit::{ScriptedGateway, answers};
    let dir = tree(&[("src/lib.rs", "mod platform {\n}\npub fn platform() {\n}\n")]);
    let root = dir.path().canonicalize().unwrap();
    let file = root.join("src/lib.rs");
    let gateway = ScriptedGateway::start(move |method, _| match method {
        "workspace/symbol" => json!([
            answers::symbol("platform", 2, &file, 1, 5),
            answers::symbol("platform", 12, &file, 3, 8),
        ]),
        "textDocument/documentSymbol" => json!([
            answers::document_symbol("platform", 2, 1, 2, 5),
            answers::document_symbol("platform", 12, 3, 4, 8),
        ]),
        _ => Value::Null,
    })
    .await;
    let placement = crate::cluster::PlacementStore::at(root.join("placement.json"));
    let servers = Servers {
        placement: &placement,
        remote: gateway.addr(),
    };
    let request = |op: &str| {
        let edit = json!({ "op": op, "symbol": "platform", "text": "{\n    x()\n}" });
        serde_json::from_value::<Request>(json!({ "edits": [edit] })).unwrap()
    };
    for op in ["add_member", "delete", "replace", "insert_after"] {
        let refused = place(&servers, &root, &request(op)).await.unwrap_err();
        assert!(
            format!("{refused:#}").contains("ambiguous (2 candidates)"),
            "{op}: {refused:#}"
        );
    }
    let (placed, _) = place(&servers, &root, &request("replace_body"))
        .await
        .unwrap();
    assert_eq!(placed.len(), 1);
}

#[test]
fn several_edits_of_one_file_are_placed_in_the_text_the_preview_read() {
    let dir = tree(&[(
        "a.rs",
        "use b;\n\nfn one() {}\nfn two() {}\nfn three() {}\n",
    )]);
    let touched = run(
        dir.path(),
        json!({"edits":[
            {"op":"append","path":"a.rs","text":"fn last() {}"},
            {"path":"a.rs","old":"one","new":"two"},
            {"op":"insert_after","path":"./a.rs","anchor":"fn two() {}\n","text":"fn middle() {}\n"},
            {"op":"insert_before","path":"a.rs","anchor":"use b;","text":"use a;\n"},
            {"op":"replace_range","path":"a.rs","range":{"start_line":5,"end_line":5},"text":"fn four() {}"},
            {"op":"prepend","path":"a.rs","text":"// first"},
        ]}),
    )
    .unwrap();
    assert_eq!(touched, ["a.rs"]);
    // `fn two() {}` is one place, though an earlier edit writes another; the two insertions at
    // the start keep their order.
    assert_eq!(
        text(dir.path(), "a.rs"),
        "use a;\n// first\nuse b;\n\nfn two() {}\nfn two() {}\nfn middle() {}\nfn four() {}\nfn last() {}\n"
    );
}

#[test]
fn ranges_are_lines_or_utf16_columns() {
    let dir = tree(&[("a.txt", "one\nd🦀e f\nthree\nfour")]);
    let root = dir.path();
    let range =
        |a, b, c, d| json!({"start_line":a,"start_character":b,"end_line":c,"end_character":d});
    run(
        root,
        json!({"edits":[
            {"op":"replace_range","path":"a.txt","range":range(2, 2, 2, 5),"text":"X"},
            {"op":"delete_range","path":"a.txt","range":{"start_line":3,"end_line":3}},
            {"op":"replace_range","path":"a.txt","range":{"start_line":4,"end_line":4},"text":"4\n5\n"},
        ]}),
    )
    .unwrap();
    assert_eq!(text(root, "a.txt"), "one\ndX f\n4\n5");
    for bad in [
        range(1, 1, 9, 1),
        range(1, 9, 1, 9),
        range(2, 3, 2, 3),
        json!({"start_line":0,"end_line":1}),
        json!({"start_line":2,"end_line":1}),
    ] {
        let edit = json!({"op":"delete_range","path":"a.txt","range":bad});
        fs::write(root.join("a.txt"), "one\nd🦀e f\n").unwrap();
        assert!(plan(root, json!({"edits":[edit]})).is_err(), "{edit}");
    }
}

#[test]
fn line_endings_and_the_final_newline_stay_as_they_were() {
    let dir = tree(&[
        ("crlf.txt", "one\r\ntwo\r\nthree"),
        ("mixed.txt", "one\r\ntwo\nthree\n"),
    ]);
    let root = dir.path();
    run(
        root,
        json!({"edits":[
            {"path":"crlf.txt","old":"one\ntwo","new":"1\n2\n2.5"},
            {"op":"append","path":"crlf.txt","text":"four\nfive\n"},
            {"op":"insert_after","path":"mixed.txt","anchor":"two\n","text":"2.5\n"},
        ]}),
    )
    .unwrap();
    assert_eq!(
        text(root, "crlf.txt"),
        "1\r\n2\r\n2.5\r\nthree\r\nfour\r\nfive"
    );
    assert_eq!(text(root, "mixed.txt"), "one\r\ntwo\n2.5\nthree\n");
}

#[test]
fn ambiguous_and_overlapping_edits_are_refused_with_their_lines() {
    let dir = tree(&[("a.rs", "let x = 1;\nlet y = 2;\nlet x = 1;\n")]);
    let root = dir.path();
    let message = refusal(
        root,
        json!({"edits":[{"op":"insert_after","path":"a.rs","anchor":"let x","text":"!"}]}),
    );
    assert!(
        message.contains("multiple times") && message.contains("lines 1, 3"),
        "{message}"
    );
    for edits in [
        json!([{"path":"a.rs","old":"y = 2","new":"z"},{"op":"delete","path":"a.rs","old":"let y"}]),
        json!([{"path":"a.rs","old":"let y = 2;","new":"z"},{"op":"insert_after","path":"a.rs","anchor":"let y","text":"!"}]),
        json!([{"op":"delete","path":"a.rs","old":"y"},{"op":"delete","path":"a.rs","old":"y"}]),
    ] {
        let message = refusal(root, json!({"edits":edits}));
        assert!(
            message.contains("overlap") && message.contains("line 2"),
            "{message}"
        );
    }
    assert!(refusal(root, json!({})).contains("edits or a patch"));
    assert!(refusal(root, json!({"edits":[{"op":"explode","path":"a.rs"}]})).contains("edits[0]"));
}

#[test]
fn files_are_created_deleted_and_moved_with_their_edits() {
    let dir = tree(&[
        ("src/old.rs", "pub fn f() {}\n"),
        ("src/gone.rs", "gone\n"),
        ("src/kept.rs", "kept\n"),
    ]);
    let root = dir.path();
    let args = json!({"edits":[
        {"op":"move_file","path":"src/old.rs","to":"lib/deep/new.rs"},
        {"path":"src/old.rs","old":"f()","new":"g()"},
        {"op":"delete_file","path":"src/gone.rs"},
        {"op":"create_file","path":"docs/a/b.md","text":"# b"},
        {"op":"create_file","path":"empty","text":""},
    ]});
    let preview = plan(root, args.clone()).unwrap();
    for part in [
        "rename from src/old.rs\nrename to lib/deep/new.rs\n",
        "+pub fn g() {}",
        "--- a/src/gone.rs\n+++ /dev/null\n",
        "--- /dev/null\n+++ b/docs/a/b.md\n",
    ] {
        assert!(preview.diff.contains(part), "{part} in {}", preview.diff);
    }
    assert_eq!(
        serde_json::to_value(&preview.changes[0]).unwrap(),
        json!({"path":"src/old.rs","effect":"move","to":"lib/deep/new.rs","added":1,"removed":1})
    );
    assert!(root.join("src/old.rs").exists() && !root.join("docs").exists());

    let touched = run(root, args).unwrap();
    for path in [
        "src/old.rs",
        "lib/deep/new.rs",
        "src/gone.rs",
        "docs/a/b.md",
    ] {
        assert!(
            touched.iter().any(|found| found == path),
            "{path} in {touched:?}"
        );
    }
    assert_eq!(text(root, "lib/deep/new.rs"), "pub fn g() {}\n");
    assert_eq!(text(root, "docs/a/b.md"), "# b");
    assert_eq!(text(root, "empty"), "");
    assert!(!root.join("src/old.rs").exists() && !root.join("src/gone.rs").exists());
    assert_eq!(text(root, "src/kept.rs"), "kept\n");
}

#[test]
fn a_file_that_is_not_text_moves_but_is_neither_edited_nor_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("logo.bin"), [0xff, 0x00, 0xfe]).unwrap();
    let delete = json!({"edits":[{"op":"delete_file","path":"logo.bin"}]});
    assert!(refusal(root, delete).contains("UTF-8"));
    run(
        root,
        json!({"edits":[{"op":"rename_file","path":"logo.bin","to":"img/logo.bin"}]}),
    )
    .unwrap();
    assert_eq!(
        fs::read(root.join("img/logo.bin")).unwrap(),
        [0xff, 0x00, 0xfe]
    );
}

#[test]
fn nothing_is_overwritten_and_no_path_leaves_the_working_tree() {
    let dir = tree(&[
        ("a.txt", "a\n"),
        ("b.txt", "b\n"),
        (".git/config", "[core]\n"),
    ]);
    let root = dir.path();
    let create = |path: &str| json!({"op":"create_file","path":path,"text":"x"});
    let rename = |path: &str, to: &str| json!({"op":"move_file","path":path,"to":to});
    for edits in [
        json!([create("a.txt")]),
        json!([rename("a.txt", "b.txt")]),
        json!([rename("a.txt", "a.txt")]),
        json!([create("a.txt/under")]),
        json!([create("../out.txt")]),
        json!([create("/tmp/out.txt")]),
        json!([create(".git/hooks/pre-commit")]),
        json!([rename("a.txt", "sub/.GIT/x")]),
        json!([{"path":".git/config","old":"core","new":"x"}]),
        json!([create("n"), create("n")]),
        json!([create("n"), create("n/under")]),
        json!([rename("a.txt", "n"), rename("b.txt", "n")]),
        json!([rename("a.txt", "n"), rename("a.txt", "m")]),
        json!([rename("a.txt", "n"), {"path":"n","old":"a","new":"b"}]),
        json!([create("n"), {"path":"n","old":"x","new":"y"}]),
        json!([{"op":"delete_file","path":"a.txt"}, {"path":"a.txt","old":"a","new":"b"}]),
        json!([{"path":"a.txt","old":"a","new":"b"}, {"op":"delete_file","path":"a.txt"}]),
    ] {
        assert!(
            plan(root, json!({"edits":edits})).is_err(),
            "accepted {edits}"
        );
    }
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("link")).unwrap();
        for edit in [
            create("link/new.txt"),
            rename("a.txt", "link/a.txt"),
            create("link"),
        ] {
            let message = refusal(root, json!({"edits":[edit]}));
            assert!(message.contains("symlink"), "{message}");
        }
    }
}

#[test]
fn a_prepared_change_that_no_longer_fits_writes_nothing() {
    let files = [("a", "a\n"), ("b", "b\n"), ("c", "c\n")];
    let args = json!({"edits":[
        {"path":"a","old":"a","new":"A"},
        {"op":"move_file","path":"b","to":"new/b"},
        {"op":"create_file","path":"d","text":"d\n"},
        {"op":"delete_file","path":"c"},
    ]});
    type Disturb = fn(&Path);
    let disturb: [(&str, Disturb); 4] = [
        ("b", |root| fs::write(root.join("b"), "changed\n").unwrap()),
        ("c", |root| fs::remove_file(root.join("c")).unwrap()),
        ("d", |root| fs::write(root.join("d"), "theirs\n").unwrap()),
        ("new/b", |root| {
            fs::create_dir(root.join("new")).unwrap();
            fs::write(root.join("new/b"), "theirs\n").unwrap();
        }),
    ];
    for (path, change) in disturb {
        let dir = tree(&files);
        let prepared = plan(dir.path(), args.clone()).unwrap().files;
        change(dir.path());
        let message = format!("{:#}", recheck(dir.path(), &prepared).unwrap_err());
        assert!(message.contains(path), "{path}: {message}");
        assert_eq!(text(dir.path(), "a"), "a\n");
    }
}

#[test]
fn a_prepared_change_is_checked_field_by_field() {
    let dir = tree(&[("a", "one\ntwo\n")]);
    let root = dir.path();
    let args = json!({"edits":[
        {"path":"a","old":"one","new":"1"},
        {"path":"a","old":"two","new":"2"},
        {"op":"move_file","path":"a","to":"b"},
    ]});
    let prepared = serde_json::to_value(&plan(root, args).unwrap().files[0]).unwrap();
    assert_eq!(prepared["effect"], "move");
    assert_eq!(prepared["absent"], "b");
    for (field, value) in [
        ("absent", json!("c")),
        ("to", json!("../b")),
        ("to", Value::Null),
        ("effect", json!("delete")),
        ("base_sha256", Value::Null),
        ("result_sha256", json!("0")),
        (
            "spans",
            json!([{"start":4,"end":7,"text":"2"},{"start":0,"end":5,"text":"1"}]),
        ),
        ("spans", json!([{"start":0,"end":99,"text":"1"}])),
    ] {
        let mut changed = prepared.clone();
        changed[field] = value;
        let refused = serde_json::from_value::<PreparedFile>(changed.clone())
            .map_err(anyhow::Error::from)
            .and_then(|file| recheck(root, &[file]));
        assert!(refused.is_err(), "accepted {changed}");
    }
    assert!(recheck(root, &[serde_json::from_value(prepared).unwrap()]).is_ok());
}

#[cfg(unix)]
#[test]
fn a_write_that_fails_halfway_reports_every_file_as_it_was() {
    use std::os::unix::fs::PermissionsExt as _;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let dir = tree(&[("a", "a\n"), ("closed/b", "b\n")]);
    let root = dir.path();
    let args = json!({"edits":[
        {"path":"a","old":"a","new":"A"},
        {"op":"create_file","path":"new/n","text":"n"},
        {"op":"delete_file","path":"closed/b"},
    ]});
    let changes = recheck(root, &plan(root, args).unwrap().files).unwrap();
    let mode = |bits| fs::set_permissions(root.join("closed"), fs::Permissions::from_mode(bits));
    mode(0o555).unwrap();
    let error = write(root, &changes).unwrap_err();
    mode(0o755).unwrap();
    assert!(format!("{error:#}").contains("undone"), "{error:#}");
    let (status, files) = state_after_failure(root, &changes);
    assert_eq!(status, "rolled_back", "{files}");
    assert_eq!(text(root, "a"), "a\n");
    assert!(!root.join("new").exists());
    // A file someone changed meanwhile is not claimed to be restored.
    fs::write(root.join("a"), "theirs\n").unwrap();
    let (status, files) = state_after_failure(root, &changes);
    assert_eq!(
        (status, &files[0]["state"]),
        ("not_confirmed", &json!("unknown"))
    );
}
