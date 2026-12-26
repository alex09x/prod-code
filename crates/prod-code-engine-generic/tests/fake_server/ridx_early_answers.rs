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

use super::{GenericLspEngine, ridx_config_declaring, started_as_ridx, workspace};
use prod_code_protocol::readiness::{BUSY_MEMBER, Busy, READING_MEMBER};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::Duration;

const SYMBOL: &str = "workspace/symbol";
const DEFINITION: &str = "textDocument/definition";
const REFERENCES: &str = "textDocument/references";
const CALLERS: &str = "callHierarchy/incomingCalls";
const HOVER: &str = "textDocument/hover";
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
        Self::with(wait, json!({ "ridx/status": 2 })).await
    }

    async fn with(wait: Duration, methods: Value) -> Self {
        let options = json!({ "minVersion": 1 });
        Self::declaring(
            wait,
            json!({ "methods": methods, "requestOptions": options }),
        )
        .await
    }

    async fn declaring(wait: Duration, ridx: Value) -> Self {
        let (dir, script) = workspace();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        let answers = root.join("answers.json");
        let mut config = ridx_config_declaring(&script, ridx);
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
        for method in [DEFINITION, REFERENCES, CALLERS, HOVER]
            .iter()
            .chain(&OTHERS)
        {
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
    // A search has read the changed files, and an item that is not in them is in no index either.
    let (answer, note) = changing.ask(SYMBOL).await.unwrap();
    assert_eq!(answer["result"], json!([]));
    assert!(note.unwrap().early.is_some());
    for method in [REFERENCES, CALLERS] {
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
/// stands for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reader_waits_when_the_text_of_the_changes_is_not_enough() {
    let changing = Changing::new(SHORT).await;
    let mut old = changing.behind();
    old.as_object_mut().unwrap().remove("outdatedFiles");
    let mut manifest = changing.behind();
    manifest["changedFiles"] = json!([changing.root.join("Cargo.toml")]);
    let mut unnamed = changing.behind();
    unnamed["changedFiles"] = json!([]);
    unnamed["changedFileCount"] = 0.into();
    for (root, is_told) in [(old, false), (manifest, false), (unnamed, true)] {
        changing.answer(root.clone(), Some("c.rs"));
        let asked = changing.asked(REFERENCES).await;
        assert!(!changing.is_early(REFERENCES).await, "{root}");
        // After the wait there is an answer from the loaded index, if the text on disk counts.
        let now = changing.asked(REFERENCES).await;
        assert_eq!(now > asked, is_told, "{root}");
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

/// A server that has just started compares its index with the files, or builds it anew after an
/// update. That took minutes, in which every question about uses was refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_that_builds_its_index_anew_answers_from_the_one_it_has() {
    let changing = Changing::new(LONG).await;
    let started = |ms: u64| {
        let mut root = changing.behind();
        root["outdatedFiles"] = Value::Null;
        root["changedFiles"] = json!([]);
        root["changedFileCount"] = 0.into();
        root["buildingForMs"] = ms.into();
        root
    };
    changing.answer(started(2000), Some("c.rs"));
    for method in [REFERENCES, CALLERS, DEFINITION, SYMBOL, HOVER] {
        let (_, note) = changing.ask(method).await.unwrap();
        let note = note.expect("the note says that it is at it").describe();
        assert!(note.starts_with("the server has just started"), "{note}");
    }
    let changing_soon = Changing::new(SHORT).await;
    changing_soon.answer(started(2000), Some("c.rs"));
    let written = changing_soon.ask_as(REFERENCES, Value::Null).await;
    assert!(written.is_err(), "a tool that writes waits: {written:?}");
    // Nobody knows yet how many files changed, and by a part of a name only a few are searched.
    let (_, note) = changing_soon.ask_as(SYMBOL, "any".into()).await.unwrap();
    assert_eq!(note.expect("not final").early, None);
    // An edit since the start does not make the rest of the index the one of now.
    let mut edited = started(2000);
    edited["root"] = json!(changing_soon.root);
    edited["changedFiles"] = json!([changing_soon.root.join("src/b.rs")]);
    edited["changedFileCount"] = 1.into();
    changing_soon.answer(edited, Some("c.rs"));
    for method in [REFERENCES, HOVER] {
        let (_, note) = changing_soon.ask(method).await.unwrap();
        let note = note.expect("not final").describe();
        assert!(note.contains("Since then src/b.rs changed"), "{note}");
    }

    // When nothing changed that is over in a moment, and then the answer is final.
    let (first, then) = (started(10), changing.current());
    let mut next = changing.answers(Value::Null, Some("c.rs"));
    next["ridx/status"] =
        json!({ "first": { "roots": [first] }, "times": 3, "then": { "roots": [then] } });
    changing.write(next);
    let (_, note) = changing.ask(REFERENCES).await.unwrap();
    assert_eq!(note, None);
}

/// Nothing is on its way after a run that failed, at a manifest say, until a file changes again.
/// Every question waited its full time, and one about uses was refused as one to ask again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_that_failed_is_not_waited_for() {
    let changing = Changing::new(LONG).await;
    let mut root = changing.behind();
    root["building"] = false.into();
    root["pendingChanges"] = true.into();
    root["changedFiles"] = json!([changing.root.join("Cargo.toml")]);
    let log = changing.root.join("target/ridx/reindex.log");
    let error = format!(
        "ridx index failed: no package `nope` (output in {})",
        log.display()
    );
    root["error"] = error.into();
    changing.answer(root.clone(), Some("c.rs"));
    let started = std::time::Instant::now();
    let why = "failed: no package `nope` (output in target/ridx/reindex.log)";
    for method in [REFERENCES, CALLERS, DEFINITION, SYMBOL, HOVER] {
        let (answer, note) = changing.ask(method).await.unwrap();
        assert_eq!(answer["result"].as_array().map(Vec::len), Some(1));
        let note = note.expect("the note says why").describe();
        assert!(note.contains(why), "{note}");
    }
    // Where something is declared a tool that writes may know, not all of its uses.
    let (_, note) = changing.ask_as(DEFINITION, Value::Null).await.unwrap();
    assert!(note.unwrap().describe().contains(why));
    let refused = changing.ask_as(REFERENCES, Value::Null).await.unwrap_err();
    let refused = format!("{refused:#}");
    assert!(
        refused.contains(why) && !refused.contains("again"),
        "{refused}"
    );
    // There is nothing more to know in a moment, so nothing is asked twice.
    changing.answer(root.clone(), None);
    let asked = changing.asked(REFERENCES).await;
    let (_, note) = changing.ask(REFERENCES).await.unwrap();
    assert!(note.is_some());
    assert_eq!(changing.asked(REFERENCES).await, asked + 1);
    assert!(started.elapsed() < Duration::from_secs(8), "no wait");

    // A server without the text on disk has nothing better for a question about uses.
    root.as_object_mut().unwrap().remove("outdatedFiles");
    changing.answer(root, Some("c.rs"));
    assert!(changing.ask(REFERENCES).await.is_err());
    // A hover said to ask again in half a minute, each time.
    for method in [DEFINITION, HOVER] {
        let (_, note) = changing.ask(method).await.unwrap();
        let note = note.expect("the note says why").describe();
        assert!(note.contains(why) && !note.contains("again"), "{note}");
    }
}

/// The index of a crate that does not compile is the one of its last text that did.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_older_text_in_a_current_index_is_told_about() {
    let changing = Changing::new(LONG).await;
    let mut root = changing.current();
    root["outdatedFiles"] = json!([changing.root.join("src/a.rs")]);
    root["outdatedFileCount"] = 1.into();
    changing.answer(root, Some("c.rs"));
    for (method, reads) in [
        (REFERENCES, json!(true)),
        (REFERENCES, Value::Null),
        (DEFINITION, json!(true)),
        (HOVER, json!(true)),
    ] {
        let (_, note) = changing.ask_as(method, reads).await.unwrap();
        let note = note.expect("the note names the file").describe();
        assert!(note.contains("an older text of src/a.rs"), "{note}");
    }
    let (_, note) = changing.ask(SYMBOL).await.unwrap();
    assert_eq!(note, None, "items are found by the text of now");
}

/// A type is one of the things that only the index knows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hover_does_not_wait_and_says_what_changed() {
    let changing = Changing::new(SHORT).await;
    let any = || Value::from("any");
    let (_, note) = changing.ask_as(HOVER, any()).await.unwrap();
    let note = note.unwrap().describe();
    assert!(note.starts_with("src/a.rs changed and is not in"), "{note}");
    assert!(note.contains("A type that comes from there"), "{note}");
    // Nobody reads the answer to an editor or to a tool that takes a type from it.
    let looks = changing.asked("ridx/status").await;
    let (_, note) = changing.ask_as(HOVER, Value::Null).await.unwrap();
    assert_eq!(note, None);
    assert_eq!(changing.asked("ridx/status").await, looks);
    // Up to 0.5 the same is known, in other words.
    let mut old = changing.behind();
    old.as_object_mut().unwrap().remove("outdatedFiles");
    changing.answer(old, Some("c.rs"));
    let (_, note) = changing.ask_as(HOVER, any()).await.unwrap();
    let note = note.unwrap().describe();
    assert!(
        note.contains("1 changed file(s) not in it yet: src/a.rs"),
        "{note}"
    );
    changing.answer(changing.current(), Some("c.rs"));
    let (_, note) = changing.ask_as(HOVER, any()).await.unwrap();
    assert_eq!(note, None);

    // ridx holds it for longer than anybody waits while it builds the first index.
    let mut first = changing.behind();
    first["indexed"] = false.into();
    changing.answer(first, Some("c.rs"));
    let asked = changing.asked(HOVER).await;
    let refused = changing.ask_as(HOVER, any()).await.unwrap_err();
    let refused = format!("{refused:#}");
    assert!(
        refused.contains("being built for the first time"),
        "{refused}"
    );
    assert_eq!(changing.asked(HOVER).await, asked);

    // Without an index, and none on its way, the answer looked final. So it did when the server had
    // no time to tell.
    let mut never = changing.current();
    never["indexed"] = false.into();
    never["error"] = "ridx index failed: no package `nope`".into();
    // The first question is there while the first run is going.
    let mut going = never.clone();
    (going["error"], going["building"]) = (Value::Null, true.into());
    let mut ends = changing.answers(Value::Null, Some("c.rs"));
    let status = |root: &Value| json!({ "roots": [root] });
    ends["ridx/status"] = json!({ "first": status(&going), "times": 2, "then": status(&never) });
    changing.write(ends);
    for _ in 0..2 {
        let (_, note) = changing.ask_as(HOVER, any()).await.unwrap();
        let note = note.unwrap().describe();
        assert!(
            note.contains("no package `nope`. There is no index"),
            "{note}"
        );
    }
    changing.write(changing.answers("silence".into(), Some("c.rs")));
    let (_, note) = changing.ask_as(HOVER, any()).await.unwrap();
    let note = note.unwrap().describe();
    assert!(note.starts_with("the server did not say in time"), "{note}");
}

/// An item whose name stands in code that is not compiled stays stale however long one waits.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deletion_that_waiting_does_not_help_says_what_does() {
    let changing = Changing::with(SHORT, json!({ "ridx/status": 2, "ridx/safeDelete": 2 })).await;
    let refused = async |root: Value, found: Option<&str>| {
        let mut answers = changing.answers(json!({ "roots": [root] }), found);
        answers["ridx/safeDelete"] =
            json!({ "refused": true, "reason": "staleIndex", "remainingUses": [] });
        changing.write(answers);
        let place = json!({ "textDocument": { "uri": changing.uri("b.rs") },
            "position": { "line": 0, "character": 0 } });
        let refused = changing.engine.ridx_safe_delete(&place).await;
        format!("{:#}", refused.expect("declared").expect_err("refused"))
    };
    let mut broken = changing.current();
    broken["outdatedFiles"] = json!([changing.root.join("src/a.rs")]);
    let why = refused(broken, None).await;
    assert!(
        why.contains("(staleIndex): The index still has an older text of src/a.rs"),
        "{why}"
    );
    let why = refused(changing.current(), Some("c.rs")).await;
    assert!(
        why.ends_with("and 1 use(s) are left: src/c.rs:1:8"),
        "{why}"
    );
    // That something has the name was told as a fact, also when ridx could not read a file.
    let why = refused(changing.current(), None).await;
    assert!(
        why.contains("it may still be used. Either code that is not compiled"),
        "{why}"
    );
    assert!(
        why.contains("or there is a source that") && why.contains("OUT_DIR"),
        "{why}"
    );
    assert!(
        why.ends_with("Look for the name with a text search"),
        "{why}"
    );
    assert!(!why.contains("again"), "{why}");
    // Nothing is known yet, or the server does not tell.
    let mut unknown = changing.current();
    unknown["outdatedFiles"] = Value::Null;
    let why = refused(unknown, None).await;
    assert!(why.contains("try again once it is reindexed"), "{why}");
}

/// Of a file whose package is not in the index ridx says that no crate includes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_of_a_package_without_an_index_is_said_to_be_one() {
    let methods = json!({ "ridx/status": 2, "textDocument/diagnostic": 1 });
    let changing = Changing::with(SHORT, methods).await;
    let manifest = "[package]\nname = \"app\"\n";
    std::fs::write(changing.root.join("Cargo.toml"), manifest).unwrap();
    let uri = changing.uri("b.rs");
    let document = json!({ "uri": uri, "languageId": "rust", "version": 1, "text": "wanted()" });
    let opened = json!({ "textDocument": document });
    let engine = &changing.engine;
    engine
        .send_notification("textDocument/didOpen", opened)
        .await
        .unwrap();
    let missing = |package: &str, kind: &str, reason: &str| {
        let mut root = changing.current();
        root["notIndexed"] = json!([{ "package": package, "target": package, "kind": kind,
            "reason": reason, "needs": ["base"] }]);
        let mut answers = changing.answers(json!({ "roots": [root] }), None);
        answers["textDocument/diagnostic"] = json!({ "kind": "full", "items": [{
            "code": "unlinked-file", "message": "This file is not included in any crates." }] });
        changing.write(answers);
    };
    let said = async || {
        let items = engine.ridx_diagnostics(&uri).await.expect("ridx").unwrap();
        items[0]["message"].as_str().unwrap().to_string()
    };
    missing("app", "lib", "dependency");
    let of_app = said().await;
    assert!(
        of_app.contains("no data for `app` of app (base does not compile). If the file belongs"),
        "{of_app}"
    );
    assert!(
        of_app.contains("until that is fixed, and `code_check`"),
        "{of_app}"
    );
    missing("app", "bin", "platform");
    let of_app = said().await;
    assert!(
        of_app.ends_with("on this node). If the file belongs there, it is in no crate here"),
        "{of_app}"
    );
    // Another package has nothing to do with it, nor has a test that needs what is not here: a new
    // file without a `mod` was explained by one of these.
    for (package, kind) in [("tool", "lib"), ("app", "test")] {
        missing(package, kind, "platform");
        assert_eq!(said().await, "This file is not included in any crates.");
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

/// An agent has a file open that another one changes. ridx takes the open document for the text of
/// now, so a rename had the lines of before and a new call was missing, without a word.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_file_that_another_session_changes_follows_the_disk() {
    let changing = Changing::new(SHORT).await;
    let engine = &changing.engine;
    let uri = changing.uri("c.rs");
    let open = async |session: u64, text: &str| {
        let document = json!({ "uri": uri, "languageId": "rust", "version": 1, "text": text });
        let opened = json!({ "textDocument": document });
        let opened = engine.send_session_notification(session, "textDocument/didOpen", opened);
        opened.await.unwrap();
    };
    let has_lines = async |count: u64| {
        let end = json!({ "line": count - 1, "character": 0 });
        engine.check_rust_position(&uri, &end).await.is_ok()
    };
    let told = async || changing.asked("textDocument/didChange").await;
    let path = changing.root.join("src/c.rs");
    open(1, "pub fn wanted() {}").await;
    std::fs::write(&path, "\n\npub fn wanted() {}").unwrap();
    assert!(!has_lines(3).await);
    changing.report(&["c.rs"]).await;
    assert!(has_lines(3).await);
    assert_eq!(told().await, 1);
    // Told again of what it has.
    changing.report(&["c.rs", "b.rs"]).await;
    assert_eq!(told().await, 1);

    // Text that nobody saved stays, and gives way to that of the disk when it is closed.
    open(2, "unsaved").await;
    let before = told().await;
    std::fs::write(&path, "\n\n\n\npub fn wanted() {}").unwrap();
    changing.report(&["c.rs"]).await;
    assert!(!has_lines(2).await);
    assert_eq!(told().await, before);
    engine.close_session(2).await.unwrap();
    assert!(has_lines(5).await);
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
    assert_eq!(changing.asked(SYMBOL).await, 4);
    // Since 0.6.0 the first answer has it.
    let declared = json!({ "methods": { "ridx/status": 2 },
        "initializationOptions": { "checkOnSave": 1 } });
    let changing = Changing::declaring(LONG, declared).await;
    changing.answer(changing.current(), Some("c.rs"));
    let (answer, _) = changing.ask(SYMBOL).await.unwrap();
    assert_eq!(answer["result"][0]["name"], "wanted", "{answer}");
    assert_eq!(changing.asked(SYMBOL).await, 1);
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
