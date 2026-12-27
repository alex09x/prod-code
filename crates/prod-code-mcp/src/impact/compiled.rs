/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Tests in code that is not compiled on the node.
//!
//! Rust Intelligence lists calls in code that a `#[cfg]` leaves out since 0.6.0, and the test
//! around one was selected like any other. Cargo then runs no test and ends well, so a change
//! looked covered on a node that has no test of it.
//!
//! The index lacks tests for other reasons too, a crate that does not compile say, and Cargo has
//! to say so. So a test is set aside only when its source has a `#[cfg]` that can leave it out.

use prod_code_protocol::readiness::Busy;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::Path;

use super::pool::SessionPool;
use super::test_cmd::rel;
use super::types::Symbol;
use crate::move_item::rust_syntax::declarations;
use crate::move_item::rust_syntax::{condition_at, edition};
use crate::move_module::syntax::declaring_file;
use crate::session::record_indexing_note;
use crate::tools::for_reading;

/// With more names than this the whole suite runs.
const ASKED_AT_MOST: usize = 25;
/// A list this long may be cut off.
const WHOLE_LIST: usize = 100;

/// Whether the items called like `test` that the server lists, all of them compiled, have it.
/// `None` when the list does not tell.
fn is_listed(root: &Path, test: &Symbol, answer: &Value) -> Option<bool> {
    let items = answer.as_array().filter(|items| items.len() < WHOLE_LIST)?;
    let is_it = |item: &Value| {
        let place = &item["location"];
        let line = place.pointer("/range/start/line").and_then(Value::as_u64);
        place["uri"]
            .as_str()
            .is_some_and(|uri| rel(root, uri) == test.file)
            && line.is_some_and(|line| line + 1 == u64::from(test.line))
    };
    Some(items.iter().any(is_it))
}

/// Whether the source says that `test` is for some builds only: a `#[cfg]` on it, on what is around
/// it, or on a `mod` line that leads to its file.
fn has_a_condition(root: &Path, test: &Symbol) -> bool {
    let mut file = root.join(&test.file);
    let Ok(text) = std::fs::read_to_string(&file) else {
        return false;
    };
    let can_go = |file: &Path, text: &str, at: usize| {
        condition_at(text, at, edition(file)).can_leave_a_test_out()
    };
    let at = crate::signature::offset_of(&text, test.line, test.col);
    if at.is_some_and(|at| can_go(&file, &text, at)) {
        return true;
    }
    // As deep as modules go, and no further in a circle.
    for _ in 0..32 {
        let own = match file.file_name().is_some_and(|name| name == "mod.rs") {
            true => file.parent().map(Path::to_path_buf),
            false => Some(file.with_extension("")),
        };
        let name = own.as_deref().and_then(Path::file_name);
        let (Some(name), Some(parent)) = (name, declaring_file(&file)) else {
            return false;
        };
        let Ok(text) = std::fs::read_to_string(&parent) else {
            return false;
        };
        let lines = declarations(&text, 0..text.len(), edition(&parent)).into_iter();
        let mut lines = lines.filter(|line| line.inline.is_none() && *line.name == *name);
        // Each platform can have a line of its own for a name.
        let Some(first) = lines.next() else {
            return false;
        };
        if can_go(&parent, &text, first.name_at)
            && lines.all(|line| can_go(&parent, &text, line.name_at))
        {
            return true;
        }
        file = parent;
    }
    false
}

/// Takes the tests that are not compiled on the node out of `tests`, names them in a note and gives
/// them back.
pub(super) async fn set_aside_uncompiled(
    sessions: &mut SessionPool<'_>,
    root: &Path,
    tests: &mut BTreeSet<Symbol>,
) -> Vec<Symbol> {
    let rust = tests
        .iter()
        .filter(|test| test.file.ends_with(".rs"))
        .take(ASKED_AT_MOST);
    let mut left_out: Vec<&Symbol> = Vec::new();
    for test in rust {
        let file = root.join(&test.file);
        let Ok(session) = sessions.session_for_file(&file).await else {
            break;
        };
        if !session.goes_by_text() {
            // The callers that an older server lists are all in compiled code.
            break;
        }
        let name = test.name.rsplit("::").next().unwrap_or(&test.name);
        let question = for_reading(&file, json!({ "query": name }));
        let answer = session.query(&file, "workspace/symbol", question).await;
        let is_missing = answer.is_ok_and(|answer| is_listed(root, test, &answer) == Some(false));
        if is_missing && has_a_condition(root, test) {
            left_out.push(test);
        }
    }
    if left_out.is_empty() {
        return Vec::new();
    }
    // Both at once: when the time ends before, all of them stay selected.
    let named = left_out
        .iter()
        .map(|test| format!("{} ({}:{})", test.name, test.file, test.line));
    let named: Vec<String> = named.collect();
    let left_out: Vec<Symbol> = left_out.into_iter().cloned().collect();
    tests.retain(|test| !left_out.contains(test));
    let note = format!(
        "Not run: {}. Such a test reaches the change, but a `#[cfg]` leaves it out on this node, \
         for another platform or feature",
        named.join(", ")
    );
    record_indexing_note(root, &Busy::early(note));
    left_out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_has_the_conditions_of_all_the_code_around_it() {
        let is_left_out = |text: &str| {
            let at = text.find("opens").unwrap();
            condition_at(text, at, ra_ap_syntax::Edition::CURRENT).can_leave_a_test_out()
        };
        for text in [
            "#[test]\nfn opens() {}",
            "#[cfg(test)]\nmod tests {\n    #[test]\n    fn opens() {}\n}",
            "#[cfg(any(test, feature = \"kit\"))]\n#[test]\nfn opens() {}",
            "#[cfg(windows)]\nmod other {}\n#[test]\nfn opens() {}",
            "#[cfg_attr(miri, ignore)]\n#[test]\nfn opens() {}",
        ] {
            assert!(!is_left_out(text), "{text}");
        }
        for text in [
            "#[cfg(windows)]\n#[test]\nfn opens() {}",
            "#[cfg(all(test, unix))]\nmod tests {\n    #[test]\n    fn opens() {}\n}",
            "mod tests {\n    #![cfg(feature = \"kit\")]\n    fn opens() {}\n}",
            "#![cfg(not(windows))]\n#[test]\nfn opens() {}",
        ] {
            assert!(is_left_out(text), "{text}");
        }
    }

    /// The line that has the module can have the condition, and then nothing in the file tells.
    #[test]
    fn a_test_has_the_condition_of_the_line_of_its_module() {
        let ws = prod_code_testkit::Workspace::new(&[
            (
                "Cargo.toml",
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            ),
            (
                "src/lib.rs",
                "#[cfg(windows)]\nmod win;\nmod plain;\n#[cfg(unix)]\nmod os;\n#[cfg(not(unix))]\nmod os;\n\
                 #[cfg(unix)]\nmod both;\n#[cfg(test)]\nmod both;\n",
            ),
            ("src/win/mod.rs", "mod deep;\n"),
            ("src/win/deep.rs", "#[test]\nfn opens() {}\n"),
            ("src/plain.rs", "#[test]\nfn opens() {}\n"),
            ("src/os.rs", "#[test]\nfn opens() {}\n"),
            ("src/both.rs", "#[test]\nfn opens() {}\n"),
            ("src/gone.rs", "#[test]\nfn opens() {}\n"),
        ]);
        let has = |file: &str| {
            let test = Symbol {
                name: "opens".into(),
                file: file.into(),
                line: 2,
                col: 4,
            };
            has_a_condition(&ws.root(), &test)
        };
        assert!(has("src/win/deep.rs") && has("src/os.rs"));
        assert!(!has("src/plain.rs") && !has("src/both.rs"));
        assert!(
            !has("src/gone.rs"),
            "that one has no line, and Cargo says so"
        );
    }

    #[test]
    fn a_test_is_known_by_its_place() {
        let root = Path::new("/w");
        let test = Symbol {
            name: "opens".to_string(),
            file: "src/mac.rs".to_string(),
            line: 5,
            col: 4,
        };
        let item = |file: &str, line: u64| {
            json!({ "name": "opens", "location": { "uri": format!("file:///w/{file}"),
                "range": { "start": { "line": line, "character": 3 } } } })
        };
        let is_listed = |items: Value| is_listed(root, &test, &items);
        assert_eq!(is_listed(json!([item("src/mac.rs", 4)])), Some(true));
        // Another platform has one of the same name.
        let others = json!([item("src/linux.rs", 4), item("src/mac.rs", 9)]);
        assert_eq!(is_listed(others), Some(false));
        assert_eq!(is_listed(json!([])), Some(false));
        assert_eq!(is_listed(Value::Null), None);
        let many: Vec<Value> = (0..100).map(|n| item("src/linux.rs", n)).collect();
        assert_eq!(is_listed(many.into()), None);
    }
}
