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

mod written;

use super::move_item;
use prod_code_testkit::{ScriptedGateway, Workspace};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Mutex;
use written::{Case, Form, cases};

const MANIFEST: &str = "[package]\nname = \"shop\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";

type Texts = BTreeMap<String, String>;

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
        let is_error = it[2].is_empty() || it[2].starts_with('E');
        let severity = if is_error { 1 } else { 2 };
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
        let uses = self.uses.iter().map(|it| {
            let (uri, start) = place(&it[0], &it[1]);
            json!({ "uri": uri, "range": { "start": start, "end": start } })
        });
        let uses = Value::Array(uses.collect());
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
                "textDocument/documentSymbol" => json!([]),
                "textDocument/references" => uses.clone(),
                "textDocument/diagnostic" => diagnostics(&findings, &uri, &texts),
                "textDocument/definition" => definition(&definitions, &uri, &params["position"]),
                _ => Value::Null,
            }
        })
        .await;
        let Some(source) = files.get(&self.from) else {
            return Err(format!("no file {}", self.from));
        };
        let (root, from, to) = (ws.root(), ws.path(&self.from), ws.path(&self.to));
        // A file that has moved is as it was, and has its mark.
        let mut places: Vec<String> = Vec::new();
        let told = match self.item == "*" {
            true => {
                let moved = crate::move_module::move_module(gateway.addr(), &root, &from, &to);
                let mut moved = moved.await.map_err(|error| format!("{error:#}"))?;
                moved.write(false).map_err(|error| format!("{error:#}"))?;
                places.extend(moved.moved.into_iter().map(|(_, new)| new));
                moved.notes
            }
            false => {
                let place = self.place_in(source);
                let moved = move_item(
                    gateway.addr(),
                    &root,
                    &from,
                    place.0,
                    place.1,
                    &to,
                    true,
                    false,
                );
                moved.await.map_err(|error| format!("{error:#}"))?.imports
            }
        };
        let told = told.join("\n");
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
        let gone = files.keys().filter(|it| !after.contains_key(*it));
        let gone: Vec<String> = gone.cloned().collect();
        after.retain(|name, text| files.get(name) != Some(text));
        for (name, text) in &mut after {
            let is_new = !files.contains_key(name) && !places.contains(name);
            *text = form.plain(name, text, is_new);
        }
        after.extend(gone.into_iter().map(|it| (it, "(gone)\n".to_string())));
        Ok(after)
    }

    /// The line and the column of the item in its file.
    fn place_in(&self, source: &str) -> (u32, u32) {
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
        crate::signature::position_at(source, at).unwrap()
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
async fn a_module_goes_with_its_files() {
    check(include_str!("cases/folder.txt")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_method_goes_to_an_impl_of_its_type() {
    check(include_str!("cases/methods.txt")).await;
}
