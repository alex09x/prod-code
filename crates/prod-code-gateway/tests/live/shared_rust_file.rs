/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::{Gateway, commit_in, text_of};
use prod_code_mcp::tools::execute_tool;
use serde_json::json;

/// Two crates without a common workspace compile one file by `#[path]` (#2456). Each had a server of
/// its own: a rename left the other crate with the old name, and a function that only the other one
/// used was deleted. This needs Rust Intelligence 0.7.4.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_two_crates_compile_is_changed_in_both() {
    let gateway = Gateway::start();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let write = |file: &str, text: &str| {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    for name in ["a", "b"] {
        let manifest =
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
        write(&format!("{name}/Cargo.toml"), &manifest);
    }
    let shared = "#[path = \"../../shared/x.rs\"]\npub mod x;\n";
    write(
        "a/src/lib.rs",
        &format!("{shared}mod y;\npub fn go() -> u8 {{\n    x::take(1)\n}}\n"),
    );
    write(
        "a/src/y.rs",
        "pub fn of_b() -> u8 {\n    1\n}\npub fn of_nobody() -> u8 {\n    2\n}\n",
    );
    write(
        "b/src/lib.rs",
        &format!(
            "{shared}#[path = \"../../a/src/y.rs\"]\nmod y;\npub fn here() -> u8 {{\n    \
             x::take(2) + y::of_b()\n}}\n"
        ),
    );
    write("shared/x.rs", "pub fn take(x: u8) -> u8 {\n    x\n}\n");
    write(".gitignore", "target\nCargo.lock\n");
    commit_in(&root);

    // The first index of both crates can take longer than one question waits, and a deletion waits
    // for none.
    let ask = async |name: &str, file: &str, line: u32, character: u32, new_name: &str| {
        let at =
            json!({ "path": file, "line": line, "character": character, "new_name": new_name });
        let mut left = 60;
        loop {
            let told = match execute_tool(gateway.addr, &root, name, at.clone()).await {
                Ok(answer) => text_of(&answer),
                Err(error) => format!("{error:#}"),
            };
            left -= 1;
            let is_early = told.contains("is being built") || told.contains("is being rebuilt");
            if left == 0 || !is_early {
                return told;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
    };
    let read = |file: &str| std::fs::read_to_string(root.join(file)).unwrap();
    let found = ask("code_references", "shared/x.rs", 1, 8, "").await;
    assert!(found.contains("a/src/lib.rs:5:8"), "{found}");
    assert!(found.contains("b/src/lib.rs:6:8"), "{found}");

    let refused = ask("code_safe_delete", "a/src/y.rs", 1, 8, "").await;
    assert!(refused.contains("b/src/lib.rs:6:"), "{refused}");
    assert!(read("a/src/y.rs").contains("fn of_b"), "{refused}");
    let deleted = ask("code_safe_delete", "a/src/y.rs", 4, 8, "").await;
    assert!(!read("a/src/y.rs").contains("of_nobody"), "{deleted}");
    let beside = ask("code_safe_delete", "shared/x.rs", 1, 8, "").await;
    assert!(beside.contains("in no package"), "{beside}");

    let renamed = ask("code_rename", "a/src/lib.rs", 5, 8, "grab").await;
    for file in ["a/src/lib.rs", "b/src/lib.rs", "shared/x.rs"] {
        let text = read(file);
        assert!(
            text.contains("grab(") && !text.contains("take("),
            "{file}: {renamed}"
        );
    }
}
