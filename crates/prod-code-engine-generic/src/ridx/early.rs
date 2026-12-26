/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Answers for who only reads them, while ridx takes up changes.
//!
//! Since 0.6.0 ridx goes by the text that a saved file has on disk until the index has it: the uses
//! and items in it count at once, and lines are those of now. What the index alone knows is
//! the type of an expression. After `fn pick` got another return type, `pick().run()` in a file
//! that did not change leads to the `run` of before. Code that a macro or a build script makes
//! from another file is that of before too. So a tool that writes edits from an answer waits for
//! the index, and who only reads it has it at once, with a note.

use anyhow::Result;
use prod_code_protocol::readiness::{
    BUSY_MEMBER, Busy, READING_ANY, READING_MEMBER, is_empty_answer,
};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

use crate::engine::GenericLspEngine;

use super::{coverage, declares_pending_changes, index_failure, loaded_index_busy};

/// In how many changed files ridx looks for items that have a part of a name.
const SEARCHED_FILES: usize = 16;

/// How long the look at the index may take. After it the question waits as usual.
const STATUS_WAIT: Duration = Duration::from_secs(1);

/// What came of asking before the index has every change.
pub(crate) enum Early {
    Answer(Value),
    /// The question has to wait. With the `ridx/status` that says so, if one was read.
    Wait(Option<Value>),
}

/// Whether a change of `file` can change what any name stands for: it says what Cargo builds, and
/// with which features and compiler.
fn is_about_the_build(file: &str) -> bool {
    let name = file.rsplit('/').next().unwrap_or(file);
    let files = [
        "Cargo.toml",
        "Cargo.lock",
        "build.rs",
        "rust-toolchain",
        "rust-toolchain.toml",
    ];
    files.contains(&name)
        || Path::new(file)
            .parent()
            .is_some_and(|dir| dir.ends_with(".cargo"))
}

/// The changed files that the index lacks, named below their root. `None` when an answer without
/// them says too little: one is about the build, or ridx does not go by the text on disk.
fn changed(status: &Value) -> Option<Vec<&str>> {
    if index_failure(status).is_some() {
        return None;
    }
    let mut changed = Vec::new();
    for root in status["roots"].as_array()? {
        // Only a server that goes by the text on disk names the files its index is older than.
        let goes_by_text = root["outdatedFiles"].is_array();
        let files = root["changedFiles"].as_array()?;
        if root["indexed"] != true || !goes_by_text || root["changedFileCount"] != files.len() {
            return None;
        }
        let base = root["root"].as_str()?;
        for file in files.iter().filter_map(Value::as_str) {
            changed.push(
                file.strip_prefix(base)
                    .unwrap_or(file)
                    .trim_start_matches('/'),
            );
        }
    }
    (!changed.iter().any(|file| is_about_the_build(file))).then_some(changed)
}

/// Whether an answer of now takes the changed files into account, by the text that they have.
pub(super) fn goes_by_text(status: &Value) -> bool {
    changed(status).is_some()
}

/// Whether the client says that nothing is written from the answer.
pub(crate) fn only_reads(params: &Value) -> bool {
    params[READING_MEMBER] == READING_ANY || params[READING_MEMBER] == true
}

/// What stands under an answer that did not wait for the `changed` files.
fn note(changed: &[&str]) -> String {
    let files = match changed {
        [file] => format!("{file} changed and is"),
        [one, two] => format!("{one} and {two} changed and are"),
        [one, two, more @ ..] => format!("{one}, {two} and {} more changed and are", more.len()),
        [] => return String::new(),
    };
    format!(
        "{files} not in the index yet. This answer goes by the saved text of Rust files. If that \
         change gives something another type or generates code, ask again in half a minute"
    )
}

/// Whether there is nothing that the question asks for. A search lists names that only resemble
/// the one it is asked for, too. Who takes `any` answer needs a name with the query in it, or no
/// more than that there is none.
fn is_nothing(answer: &Value, params: &Value, any: bool) -> bool {
    let Some(query) = params["query"].as_str() else {
        return answer.get("error").is_some() || (!any && is_empty_answer(answer));
    };
    let name = query.trim().trim_end_matches("()");
    let name = name.rsplit([':', '.']).next().unwrap_or(name);
    let part = name.to_lowercase();
    let is_it = |found: &str| {
        found == name || (any && !part.is_empty() && found.to_lowercase().contains(&part))
    };
    let mut found = answer["result"].as_array().into_iter().flatten();
    !found.any(|symbol| symbol["name"].as_str().is_some_and(is_it))
}

impl GenericLspEngine {
    /// The answer to a question of who only reads it, if it does not have to wait for the changes
    /// of the moment. When there is nothing, the index may still know better in a few seconds, so
    /// the question waits, unless the client says that it takes any answer.
    pub(crate) async fn answer_early(
        &self,
        method: &str,
        params: &Value,
        timeout: Duration,
    ) -> Result<Early> {
        if !only_reads(params) || !self.caps_satisfy(declares_pending_changes).await {
            return Ok(Early::Wait(None));
        }
        let limit = self.config.index_wait.min(STATUS_WAIT);
        let status = tokio::time::timeout(limit, self.ridx_status_with_changes(limit)).await;
        let Ok(Ok(status)) = status else {
            return Ok(Early::Wait(None));
        };
        let files = changed(&status).filter(|files| !files.is_empty());
        let (Some(files), Some(busy)) = (files, loaded_index_busy(&status, Duration::ZERO)) else {
            return Ok(Early::Wait(Some(status)));
        };
        let any = params[READING_MEMBER] == READING_ANY;
        if any && params["query"].is_string() && files.len() > SEARCHED_FILES {
            return Ok(Early::Wait(Some(status)));
        }
        let mut busy = Busy::early(note(&files), busy);
        // Waiting does not bring targets into the index that do not compile.
        let lacking = coverage::uses_left_out(method, &status);
        busy.not_indexed = lacking.and_then(|busy| busy.not_indexed);
        let mut answer = self.ask(method, params, timeout).await?;
        if is_nothing(&answer, params, any) {
            return Ok(Early::Wait(Some(status)));
        }
        answer[BUSY_MEMBER] = serde_json::to_value(busy)?;
        Ok(Early::Answer(answer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_server_that_goes_by_the_text_of_changed_sources_can_answer_early() {
        let root = |files: Value, count: u64| {
            json!({ "root": "/w", "indexed": true, "building": true, "outdatedFiles": [],
                "changedFiles": files, "changedFileCount": count })
        };
        let names = |roots: Value| {
            let status = json!({ "roots": roots });
            changed(&status).map(|files| files.join(" "))
        };
        let two = json!(["/w/src/a.rs", "/w/b.rs"]);
        assert_eq!(
            names(json!([root(two.clone(), 2)])).unwrap(),
            "src/a.rs b.rs"
        );
        assert_eq!(names(json!([root(json!([]), 0)])).unwrap(), "");
        // ridx names a hundred files at most.
        assert_eq!(names(json!([root(two, 101)])), None);
        for file in [
            "Cargo.toml",
            "a/build.rs",
            ".cargo/config.toml",
            "rust-toolchain",
        ] {
            let files = json!(["/w/src/a.rs", format!("/w/{file}")]);
            assert_eq!(names(json!([root(files, 2)])), None, "{file}");
        }
        for file in [
            "src/rebuild.rs",
            "src/words.json",
            "ci/cargo.toml",
            ".cargo.yml",
        ] {
            let files = json!([format!("/w/{file}")]);
            assert_eq!(names(json!([root(files, 1)])).unwrap(), file);
        }

        // Every root has to have an index, and to say which files that is older than.
        let one = root(json!(["/w/b.rs"]), 1);
        for (member, value) in [
            ("indexed", json!(false)),
            ("outdatedFiles", json!(null)),
            ("changedFiles", json!(null)),
        ] {
            let mut other = root(json!([]), 0);
            assert_eq!(names(json!([one, other])).unwrap(), "b.rs");
            other[member] = value;
            assert_eq!(names(json!([one, other])), None, "{member}");
        }
        let mut failed = root(json!([]), 0);
        failed["error"] = "no driver".into();
        assert_eq!(
            names(json!([one, failed])).unwrap(),
            "b.rs",
            "its next run is going"
        );
        failed["building"] = false.into();
        assert_eq!(names(json!([one, failed])), None);
        assert_eq!(changed(&json!({})), None);
    }

    #[test]
    fn a_note_names_the_files_and_what_their_text_does_not_tell() {
        let one = "a.rs changed and is not in the index yet. This answer goes by the saved text of \
                   Rust files. If that change gives something another type or generates code, \
                   ask again in half a minute";
        assert_eq!(note(&["a.rs"]), one);
        let two = "a.rs and b.rs changed and are not in the index yet. This answer";
        assert!(note(&["a.rs", "b.rs"]).starts_with(two));
        assert!(
            note(&["a.rs", "b.rs", "c.rs", "d.rs"]).starts_with("a.rs, b.rs and 2 more changed")
        );
    }

    #[test]
    fn a_search_that_has_only_names_like_the_one_it_is_for_has_nothing() {
        let found = json!({ "result": [{ "name": "running" }, { "name": "run" }] });
        let has = |query: &str, any: bool| !is_nothing(&found, &json!({ "query": query }), any);
        for query in ["run", " Runner::run() ", "app.Runner.run"] {
            assert!(has(query, false), "{query}");
        }
        for query in ["ru", "Run", "Runner::ran", "run::", ""] {
            assert!(!has(query, false), "{query}");
        }
        // Who lists what has the query in it.
        for query in ["ru", " Run", "NIN", "Runner::ru", "Runner::run()"] {
            assert!(has(query, true), "{query}");
        }
        assert!(!has("rung", true) && !has("", true) && !has("run::", true));
        let none = json!({ "result": [] });
        assert!(is_nothing(&none, &json!({ "query": "run" }), true));

        let place = json!({});
        for some in [
            json!([{ "uri": "file:///a.rs" }]),
            json!({ "uri": "file:///a.rs" }),
        ] {
            assert!(!is_nothing(&json!({ "result": some }), &place, false));
        }
        for nothing in [json!({ "result": null }), none] {
            assert!(is_nothing(&nothing, &place, false), "{nothing}");
            assert!(!is_nothing(&nothing, &place, true), "{nothing}");
        }
        let failed = json!({ "error": { "code": -32803 } });
        assert!(is_nothing(&failed, &place, false) && is_nothing(&failed, &place, true));
    }
}
