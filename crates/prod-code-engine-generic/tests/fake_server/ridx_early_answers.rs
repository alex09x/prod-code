/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! While ridx takes up changes, who only reads an answer has it at once. A tool that writes edits
//! from it waits for the new index, as before.

use super::{GenericLspEngine, ridx_config, started_as_ridx, workspace};
use prod_code_protocol::readiness::{BUSY_MEMBER, Busy, READING_MEMBER};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::Duration;

const SYMBOL: &str = "workspace/symbol";
const DEFINITION: &str = "textDocument/definition";
const REFERENCES: &str = "textDocument/references";
const CALLERS: &str = "callHierarchy/incomingCalls";
const OTHERS: [&str; 3] = [
    "textDocument/implementation",
    "textDocument/prepareCallHierarchy",
    "callHierarchy/outgoingCalls",
];
/// Three times the longest wait of a question.
const LONG: Duration = Duration::from_secs(30);
const SHORT: Duration = Duration::from_secs(1);

/// A checkout whose `src/a.rs` changed, and the ridx that is still at it.
struct Changing {
    _dir: tempfile::TempDir,
    root: PathBuf,
    engine: GenericLspEngine,
    answers: PathBuf,
}

impl Changing {
    /// The index has `wanted` in `src/c.rs`.
    async fn new(wait: Duration) -> Self {
        let (dir, script) = workspace();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        let answers = root.join("answers.json");
        let mut config = ridx_config(&script, json!({ "ridx/status": 2 }));
        config.command = started_as_ridx(&root);
        config.index_wait = wait;
        let path = answers.display().to_string();
        config.env.insert("FAKE_ANSWERS".to_string(), path);
        std::fs::write(&answers, "{}").unwrap();
        for (file, text) in [
            ("a.rs", ""),
            ("b.rs", "wanted()"),
            ("c.rs", "pub fn wanted() {}"),
        ] {
            std::fs::write(root.join("src").join(file), text).unwrap();
        }
        let engine = GenericLspEngine::spawn(&root, config).await.unwrap();
        let this = Self {
            _dir: dir,
            root,
            engine,
            answers,
        };
        this.answer(this.behind(), Some("c.rs"));
        this
    }

    fn uri(&self, file: &str) -> String {
        let uri = url::Url::from_file_path(self.root.join("src").join(file)).unwrap();
        uri.to_string()
    }

    fn current(&self) -> Value {
        json!({ "root": self.root, "indexed": true, "building": false, "error": null,
            "outdatedFiles": [], "changedFiles": [], "changedFileCount": 0 })
    }

    fn behind(&self) -> Value {
        let mut root = self.current();
        root["building"] = true.into();
        root["buildingForMs"] = 3000.into();
        root["changedFiles"] = json!([self.root.join("src/a.rs")]);
        root["changedFileCount"] = 1.into();
        root
    }

    /// The answers of the server from now on: every one leads to the first line of `found`.
    fn answer(&self, root: Value, found: Option<&str>) {
        self.write(self.answers(json!({ "roots": [root] }), found));
    }

    fn answers(&self, status: Value, found: Option<&str>) -> Value {
        let place = found.map(|file| {
            let range = json!({ "start": { "line": 0, "character": 7 }, "end": { "line": 0, "character": 13 } });
            json!({ "uri": self.uri(file), "range": range })
        });
        let places: Vec<Value> = place.into_iter().collect();
        let symbol = |place: &Value| json!({ "name": "wanted", "kind": 12, "location": place });
        let mut answers = json!({ "ridx/status": status });
        for method in [DEFINITION, REFERENCES, CALLERS].iter().chain(&OTHERS) {
            answers[*method] = json!(places);
        }
        answers[SYMBOL] = places.iter().map(symbol).collect();
        answers
    }

    fn write(&self, answers: Value) {
        // Renamed, so that the server never reads half of it.
        let new = self.answers.with_extension("new");
        std::fs::write(&new, answers.to_string()).unwrap();
        std::fs::rename(new, &self.answers).unwrap();
    }

    /// Tells the server that `files` changed, as the gateway does after a sync.
    async fn report(&self, files: &[&str]) {
        let event = |file: &&str| json!({ "uri": self.uri(file), "type": 2 });
        let events = json!({ "changes": files.iter().map(event).collect::<Vec<_>>() });
        let method = "workspace/didChangeWatchedFiles";
        self.engine.send_notification(method, events).await.unwrap();
    }

    /// `reads` is how the client says that it only reads the answer, `null` for one that does not.
    async fn ask_as(&self, method: &str, reads: Value) -> anyhow::Result<(Value, Option<Busy>)> {
        let mut params = match method {
            SYMBOL => json!({ "query": "wanted" }),
            _ if method.starts_with("call") => {
                json!({ "item": { "name": "wanted", "uri": self.uri("b.rs") } })
            }
            _ => {
                json!({ "textDocument": { "uri": self.uri("b.rs") }, "position": { "line": 0, "character": 0 } })
            }
        };
        if !reads.is_null() {
            params[READING_MEMBER] = reads;
        }
        let answer = self.engine.send_request(method, params).await?;
        let note = serde_json::from_value(answer[BUSY_MEMBER].clone()).ok();
        Ok((answer, note))
    }

    /// Asked by a client that only reads the answer.
    async fn ask(&self, method: &str) -> anyhow::Result<(Value, Option<Busy>)> {
        self.ask_as(method, true.into()).await
    }

    /// Whether a reader is answered without waiting for the change.
    async fn is_early(&self, method: &str) -> bool {
        match self.ask(method).await {
            Ok((_, note)) => note.is_some_and(|note| note.early.is_some()),
            Err(refused) => {
                assert!(
                    format!("{refused:#}").contains("being rebuilt"),
                    "{refused:#}"
                );
                false
            }
        }
    }

    /// How often the server was asked `method`.
    async fn asked(&self, method: &str) -> usize {
        let seen = self.engine.send_request("prodCode/seen", json!({})).await;
        let seen = seen.unwrap()["result"].as_array().unwrap().clone();
        seen.iter().filter(|seen| *seen == method).count()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn who_only_reads_is_answered_at_once() {
    let changing = Changing::new(LONG).await;
    for method in [SYMBOL, DEFINITION, REFERENCES, CALLERS]
        .iter()
        .chain(&OTHERS)
    {
        let (answer, note) = changing.ask(method).await.unwrap();
        assert_eq!(
            answer["result"].as_array().map(Vec::len),
            Some(1),
            "{answer}"
        );
        let note = note.expect("the note names the change");
        let said =
            "src/a.rs changed and is not in the index yet. This answer goes by the saved text";
        assert!(
            note.describe().starts_with(said),
            "{method}: {}",
            note.describe()
        );
        // A client that does not know the new member is not told to ask again.
        assert!(note.unreported);
    }
}

/// A refactoring writes from the answer. A changed type can give a name in another file a new
/// target, and a name can stand for a new item as well.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn who_may_write_waits_for_the_index() {
    let changing = Changing::new(SHORT).await;
    for method in [SYMBOL, DEFINITION, REFERENCES, CALLERS] {
        let answer = changing.ask_as(method, Value::Null).await;
        // Where something is declared comes from the loaded index once the wait is over.
        let is_told = [SYMBOL, DEFINITION].contains(&method);
        match answer {
            Ok((answer, note)) => {
                assert!(is_told, "{answer}");
                assert_eq!(note.unwrap().early, None);
            }
            Err(refused) => assert!(
                format!("{refused:#}").contains("being rebuilt"),
                "{refused:#}"
            ),
        }
        assert_eq!(changing.asked(method).await > 0, is_told, "{method}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn that_there_is_nothing_is_told_by_the_next_index() {
    let changing = Changing::new(SHORT).await;
    changing.answer(changing.behind(), None);
    for method in [SYMBOL, REFERENCES, CALLERS] {
        // After the wait that is told all the same, as something to ask again.
        let (answer, note) = changing.ask(method).await.unwrap();
        assert_eq!(answer["result"], json!([]));
        let note = note.unwrap();
        assert!(note.early.is_none() && !note.unreported, "{note:?}");
    }
    // Deep in a call tree a function need not have callers.
    let (answer, note) = changing.ask_as(CALLERS, "any".into()).await.unwrap();
    assert_eq!(answer["result"], json!([]));
    assert!(note.unwrap().early.is_some());
    // The next index has it, and that answer is final.
    let changing = Changing::new(LONG).await;
    let (behind, current) = (
        json!({ "roots": [changing.behind()] }),
        json!({ "roots": [changing.current()] }),
    );
    let mut next = changing.answers(Value::Null, Some("c.rs"));
    next["ridx/status"] = json!({ "first": behind, "times": 2, "then": current });
    next[REFERENCES] = json!({ "first": [], "times": 1, "then": next[REFERENCES] });
    changing.write(next);
    let (answer, note) = changing.ask(REFERENCES).await.unwrap();
    assert_eq!(
        (answer["result"].as_array().map(Vec::len), note),
        (Some(1), None)
    );
    assert_eq!(changing.asked(REFERENCES).await, 2);

    // With a current index a question is asked once, after one look at the status.
    let looks = changing.asked("ridx/status").await;
    changing.ask(REFERENCES).await.unwrap();
    assert_eq!(changing.asked(REFERENCES).await, 3);
    assert_eq!(changing.asked("ridx/status").await, looks + 1);
}

/// Up to 0.5 ridx answers from the text that it has indexed. A manifest can change what any name
/// stands for. When ridx starts it compares its index with the files and names none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reader_waits_when_the_text_of_the_changes_is_not_enough() {
    let changing = Changing::new(SHORT).await;
    for (member, value, is_told) in [
        ("outdatedFiles", Value::Null, false),
        (
            "changedFiles",
            json!([changing.root.join("Cargo.toml")]),
            false,
        ),
        ("changedFiles", json!([]), true),
    ] {
        let mut root = changing.behind();
        root[member] = value;
        root["changedFileCount"] = root["changedFiles"].as_array().unwrap().len().into();
        changing.answer(root, Some("c.rs"));
        let asked = changing.asked(REFERENCES).await;
        assert!(!changing.is_early(REFERENCES).await, "{member}");
        // After the wait there is an answer from the loaded index, if the text on disk counts.
        let now = changing.asked(REFERENCES).await;
        assert_eq!(now > asked, is_told, "{member}");
    }
    changing.answer(changing.behind(), Some("c.rs"));
    assert!(changing.is_early(REFERENCES).await);

    // Items that have a part of a name are looked for in sixteen changed files. One that is called
    // like that is found in any.
    for (count, is_early) in [(16, true), (17, false)] {
        let mut root = changing.behind();
        let file = |n| changing.root.join(format!("src/{n}.rs"));
        root["changedFiles"] = (0..count).map(|n| json!(file(n))).collect();
        root["changedFileCount"] = count.into();
        changing.answer(root, Some("c.rs"));
        let (_, note) = changing.ask_as(SYMBOL, "any".into()).await.unwrap();
        assert_eq!(note.unwrap().early.is_some(), is_early, "{count}");
        assert!(changing.is_early(SYMBOL).await);
    }
}

/// A target that does not compile stays without an index, however long one waits.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn uses_in_targets_without_an_index_are_told_about_at_once() {
    let changing = Changing::new(LONG).await;
    let mut root = changing.behind();
    root["notIndexed"] = json!([{ "package": "b", "target": "b", "reason": "doesNotCompile" }]);
    changing.answer(root, Some("c.rs"));
    for method in [REFERENCES, DEFINITION] {
        let (_, note) = changing.ask(method).await.unwrap();
        let note = note.unwrap();
        assert!(note.early.is_some());
        assert_eq!(note.not_indexed.is_some(), method == REFERENCES);
    }
}

/// ridx leaves a function out when a type or a crate has the letters of its name. It is asked for
/// by its path too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_function_that_a_search_by_name_leaves_out_is_found_by_its_path() {
    let changing = Changing::new(LONG).await;
    for root in [changing.behind(), changing.current()] {
        let mut answers = changing.answers(json!({ "roots": [root] }), Some("c.rs"));
        answers["workspace/symbol ::wanted"] = answers[SYMBOL].take();
        answers[SYMBOL] = json!([]);
        changing.write(answers);
        let (answer, note) = changing.ask(SYMBOL).await.unwrap();
        assert_eq!(answer["result"][0]["name"], "wanted", "{answer}");
        assert_eq!(note.is_some(), root["building"] == true);
    }
}

/// A server that is at something else when the wait ends does not say how far its index is. The
/// question is answered from the loaded one all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_that_ends_without_a_last_status_is_no_failure() {
    let changing = Changing::new(Duration::from_secs(2)).await;
    let behind = json!({ "roots": [changing.behind()] });
    let status = json!({ "first": behind, "times": 3, "then": "silence" });
    changing.write(changing.answers(status, Some("c.rs")));
    let asked = changing.ask_as(DEFINITION, Value::Null).await;
    let (answer, note) = asked.expect("answered from the loaded index");
    assert_eq!(answer["result"][0]["uri"], changing.uri("c.rs"));
    let note = note.expect("not final");
    assert_eq!(
        (note.title.as_str(), note.early),
        ("rebuilding its index", None)
    );
}

/// Until ridx has read an event its status calls the index current. The engine knows better.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_that_the_server_has_not_taken_up_is_waited_for() {
    let changing = Changing::new(SHORT).await;
    let (behind, current) = (
        json!({ "roots": [changing.behind()] }),
        json!({ "roots": [changing.current()] }),
    );
    let status = json!({ "first": current, "times": 1, "then": behind });
    changing.write(changing.answers(status, Some("c.rs")));
    changing.report(&["a.rs"]).await;
    let refused = changing
        .ask_as(REFERENCES, Value::Null)
        .await
        .expect_err("refused");
    assert!(
        format!("{refused:#}").contains("being rebuilt"),
        "{refused:#}"
    );
    assert_eq!(
        changing.asked(REFERENCES).await,
        0,
        "asked of an index without the change"
    );

    // A file that has the text of the index is never listed, and holds nothing up for long.
    changing.answer(changing.current(), Some("c.rs"));
    changing.report(&["b.rs"]).await;
    let (_, note) = changing.ask(REFERENCES).await.unwrap();
    assert_eq!(note, None);
    let looks = changing.asked("ridx/status").await;
    changing.ask(REFERENCES).await.unwrap();
    assert_eq!(changing.asked("ridx/status").await, looks + 1);
}
