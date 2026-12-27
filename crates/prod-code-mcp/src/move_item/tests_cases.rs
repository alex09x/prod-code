/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Moves that are written down as texts in `cases/`: the files before, and those that change. The
//! analyzer lists no uses and finds no errors, so all of it comes from the sources.

use super::move_item;
use prod_code_testkit::{ScriptedGateway, Workspace};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Mutex;

const MANIFEST: &str = "[package]\nname = \"shop\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";

type Texts = BTreeMap<String, String>;

/// `##### title`, `item: from -> to`, the files behind `===`, and then what comes of it: the files
/// that change behind `>>>`, or a part of the refusal behind `!!!`. A line `??? file | place | code |
/// message` is what the compiler finds at the first `place` in the file as the move leaves it. With
/// `| file: text` it does so until that file has the text, or with `| file! text` until it is gone. A
/// line `+++ text` is a part of what the answer tells. `@@@ file | shelf.size | other | size` is what the
/// analyzer says of the last name in a place: it is declared at the other one.
#[derive(Default)]
struct Case {
    title: String,
    item: String,
    from: String,
    to: String,
    before: Texts,
    after: Texts,
    refusal: Option<String>,
    findings: Vec<Vec<String>>,
    definitions: Vec<Vec<String>>,
    notes: Vec<String>,
}

/// The findings about `file`, which is one of the `texts`.
fn diagnostics(findings: &[Vec<String>], file: &str, texts: &Texts) -> Value {
    let has = |file: &str, text: &str| {
        let mut files = texts.iter().filter(|(it, _)| it.ends_with(file));
        files.any(|(_, it)| it.contains(text))
    };
    let text = texts.get(file).map_or("", String::as_str);
    let found = findings.iter().filter_map(|it| {
        let is_over = it.iter().skip(4).any(|it| match it.split_once(": ") {
            Some((file, text)) => has(file, text),
            None => it
                .split_once("! ")
                .is_some_and(|(file, text)| !has(file, text)),
        });
        let at = text
            .find(&it[1])
            .filter(|_| file.ends_with(&it[0]) && !is_over)?;
        let (line, column) = crate::signature::position_at(text, at).ok()?;
        let place = json!({ "line": line - 1, "character": column - 1 });
        let severity = if it[2].starts_with('E') { 1 } else { 2 };
        Some(json!({
            "range": { "start": place, "end": place },
            "severity": severity, "code": it[2], "message": it[3],
        }))
    });
    json!({ "kind": "full", "items": found.collect::<Vec<_>>() })
}

/// A file, and a place in it.
type Spot = (String, Value);

/// What the analyzer says of a place: that of another one.
fn definition(all: &[(Spot, Spot)], uri: &str, at: &Value) -> Value {
    let mut found = all
        .iter()
        .filter(|((file, start), _)| file == uri && start == at);
    found.next().map_or(
        Value::Null,
        |(_, (uri, start))| json!([{ "uri": uri, "range": { "start": start, "end": start } }]),
    )
}

fn cases(text: &str) -> Vec<Case> {
    let mut found: Vec<Case> = Vec::new();
    // Where the lines of a file go.
    let mut open: Option<(bool, String)> = None;
    for line in text.lines() {
        if let Some(title) = line.strip_prefix("##### ") {
            // A blank line stands between two of them.
            if let (Some(case), Some((is_after, file))) = (found.last_mut(), &open) {
                let texts = if *is_after {
                    &mut case.after
                } else {
                    &mut case.before
                };
                let text = texts.get_mut(file);
                let _ = text.is_some_and(|it| it.ends_with("\n") && it.pop().is_some());
            }
            found.push(Case {
                title: title.to_string(),
                ..Case::default()
            });
            open = None;
            continue;
        }
        let Some(case) = found.last_mut() else {
            continue;
        };
        let sign = line.split(' ').next().unwrap_or_default();
        let rest = line[sign.len()..].trim().to_string();
        match (sign, &open) {
            ("===", _) => open = Some((false, rest)),
            (">>>", _) => {
                case.after.entry(rest.clone()).or_default();
                open = Some((true, rest));
            }
            ("???", _) => {
                let parts = rest.split(" | ").map(|it| it.replace("\\n", "\n"));
                case.findings.push(parts.collect());
                open = None;
            }
            ("@@@", _) => {
                let parts = rest.split(" | ").map(String::from);
                case.definitions.push(parts.collect());
                open = None;
            }
            ("+++", _) => {
                case.notes.push(rest);
                open = None;
            }
            ("!!!", _) => {
                case.refusal = Some(rest);
                open = None;
            }
            (_, Some((is_after, file))) => {
                let texts = match is_after {
                    true => &mut case.after,
                    false => &mut case.before,
                };
                let text = texts.entry(file.clone()).or_default();
                text.push_str(line);
                text.push('\n');
            }
            (_, None) if line.contains(" -> ") => {
                let (item, way) = line.split_once(": ").unwrap();
                let (from, to) = way.split_once(" -> ").unwrap();
                [case.item, case.from, case.to] = [item, from, to].map(String::from);
            }
            _ => {}
        }
    }
    found
}

/// How the files of a case are written. The move leaves them so.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    Plain,
    Windows,
    Marked,
}

impl Form {
    fn of(self, name: &str, text: &str) -> String {
        match self {
            Form::Windows => text.replace('\n', "\r\n"),
            Form::Marked if name.ends_with(".rs") => format!("\u{feff}{text}"),
            _ => text.to_string(),
        }
    }

    /// The text that is written so. A new file has no mark.
    fn plain(self, name: &str, text: &str, is_new: bool) -> String {
        match self {
            Form::Windows => {
                assert_eq!(
                    text.matches('\n').count(),
                    text.matches("\r\n").count(),
                    "{text:?}"
                );
                text.replace("\r\n", "\n")
            }
            Form::Marked if !is_new && name.ends_with(".rs") => {
                let text = text.strip_prefix('\u{feff}');
                text.expect("the mark is still there").to_string()
            }
            _ => text.to_string(),
        }
    }
}

impl Case {
    /// The files that the move changes, or why there is none.
    async fn moved(&self, form: Form) -> Result<Texts, String> {
        let mut files = self.before.clone();
        let manifest = || MANIFEST.to_string();
        files.entry("Cargo.toml".into()).or_insert_with(manifest);
        for (name, text) in &mut files {
            *text = form.of(name, text);
        }
        let all: Vec<(&str, &str)> = files
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let ws = Workspace::new(&all);
        let mut findings = self.findings.clone();
        for it in &mut findings {
            it[1] = Form::of(form, "", &it[1]);
            let until = it.iter_mut().skip(4);
            until.for_each(|it| *it = Form::of(form, "", it));
        }
        let texts: Mutex<Texts> = Mutex::default();
        let place = |file: &str, word: &str| {
            let text = &files[file];
            let word = Form::of(form, "", word);
            let is_letter = |it: char| it.is_alphanumeric() || it == '_';
            let name = word.trim_end_matches(is_letter).len();
            let at = text
                .find(&word)
                .unwrap_or_else(|| panic!("no {word} in {file}"))
                + name;
            let (line, column) = crate::signature::position_at(text, at).unwrap();
            let uri = url::Url::from_file_path(ws.path(file)).unwrap().to_string();
            let start = json!({ "line": line - 1, "character": column - 1 });
            (uri, start)
        };
        let definitions = self.definitions.iter();
        let definitions: Vec<_> = definitions
            .map(|it| (place(&it[0], &it[1]), place(&it[2], &it[3])))
            .collect();
        let gateway = ScriptedGateway::start(move |method, params| {
            let mut texts = texts.lock().unwrap();
            let document = &params["textDocument"];
            let uri = document["uri"].as_str().unwrap_or_default().to_string();
            match method {
                "textDocument/didOpen" => {
                    let text = document["text"].as_str().unwrap_or_default();
                    texts.insert(uri, text.to_string());
                    Value::Null
                }
                "textDocument/documentSymbol" | "textDocument/references" => json!([]),
                "textDocument/diagnostic" => diagnostics(&findings, &uri, &texts),
                "textDocument/definition" => definition(&definitions, &uri, &params["position"]),
                _ => Value::Null,
            }
        })
        .await;
        let Some(source) = files.get(&self.from) else {
            return Err(format!("no file {}", self.from));
        };
        let word = "(fn|struct|enum|trait|type|const|static|mod|union|macro_rules!)";
        let pattern = format!(r"\b{word} (r#)?{}\b", regex::escape(&self.item));
        let pattern = regex::Regex::new(&pattern).unwrap();
        let mut at = pattern.find_iter(source);
        // `mod parse;` beside `fn parse` is not the one that is meant.
        let is_line = |it: &regex::Match| {
            it.as_str().starts_with("mod") && source[it.end()..].starts_with(';')
        };
        let at = at.find(|it| !is_line(it));
        let at = at.unwrap_or_else(|| panic!("no {} in {}", self.item, self.title));
        let at = at.end() - self.item.len();
        let (line, column) = crate::signature::position_at(source, at).unwrap();
        let (root, from, to) = (ws.root(), ws.path(&self.from), ws.path(&self.to));
        let moved = move_item(gateway.addr(), &root, &from, line, column, &to, true, false);
        let moved = moved.await.map_err(|error| format!("{error:#}"))?;
        let told = moved.imports.join("\n");
        if let Some(note) = self.notes.iter().find(|it| !told.contains(it.as_str())) {
            return Err(format!("no `{note}` in\n{told}"));
        }
        let mut after = Texts::new();
        for entry in ignore::Walk::new(ws.root()).flatten() {
            if entry.path().is_file() {
                let name = entry.path().strip_prefix(ws.root()).unwrap();
                let text = std::fs::read_to_string(entry.path()).unwrap();
                after.insert(name.to_string_lossy().replace('\\', "/"), text);
            }
        }
        after.retain(|name, text| files.get(name) != Some(text));
        for (name, text) in &mut after {
            *text = form.plain(name, text, !files.contains_key(name));
        }
        Ok(after)
    }
}

/// Runs all moves of a text, and shows the files of those that come out in another way.
async fn check(text: &str) {
    let mut wrong = String::new();
    let all = cases(text);
    assert!(!all.is_empty());
    let forms = [Form::Plain, Form::Windows, Form::Marked];
    let all = all.iter().flat_map(|it| forms.map(|form| (it, form)));
    for (case, form) in all {
        let moved = case.moved(form).await;
        let is_right = match (&moved, &case.refusal) {
            (Ok(after), None) => *after == case.after,
            (Err(why), Some(part)) => why.contains(part.as_str()),
            _ => false,
        };
        if is_right {
            continue;
        }
        let how = match form {
            Form::Plain => String::new(),
            form => format!(" [{form:?}]"),
        };
        wrong.push_str(&format!("##### {}{how}\n", case.title));
        match moved {
            Ok(after) => {
                let files = after
                    .iter()
                    .map(|(name, text)| format!(">>> {name}\n{text}"));
                wrong.extend(files);
            }
            Err(why) => wrong.push_str(&format!("!!! {why}\n")),
        }
    }
    assert!(wrong.is_empty(), "\n{wrong}");
}

#[tokio::test]
async fn an_item_has_what_it_needs() {
    check(include_str!("cases/needs.txt")).await;
}

#[tokio::test]
async fn the_code_that_uses_it_goes_on_having_it() {
    check(include_str!("cases/callers.txt")).await;
}

#[tokio::test]
async fn others_go_on_having_it_and_no_name_clashes() {
    check(include_str!("cases/facade.txt")).await;
}

#[tokio::test]
async fn comments_and_blank_lines_stay_where_they_belong() {
    check(include_str!("cases/texts.txt")).await;
}

#[tokio::test]
async fn the_compiler_tells_what_is_missing_or_spare() {
    check(include_str!("cases/compiler.txt")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn code_in_blocks_and_macros_goes_on_having_it() {
    check(include_str!("cases/blocks.txt")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_item_takes_what_its_macros_and_paths_need() {
    check(include_str!("cases/macros.txt")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_method_goes_to_an_impl_of_its_type() {
    check(include_str!("cases/methods.txt")).await;
}
