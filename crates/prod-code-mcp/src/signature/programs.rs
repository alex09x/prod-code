/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A Rust file that several programs compile, such as `tests/common/mod.rs`. Asked at a
//! declaration there, Rust Intelligence up to 0.6.0 answers for one of the programs. Later versions
//! answer for those that the index has, and none knows the uses in a program that does not compile.

use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::Path;

use super::references::parse_locations;
use super::types::Reference;
use crate::move_item::programs::programs;

/// The most places of one program that are asked for what they mean, and the most of one whose uses
/// the analyzer has told in part.
const MOST_ASKED: usize = 200;
const MOST_LEFT: usize = 40;

/// What another program has of a name.
pub(crate) struct Elsewhere {
    /// Where the program uses the name.
    pub at: Reference,
    /// The uses that the analyzer knows from there.
    pub uses: Vec<Reference>,
    /// Those that the sources tell. The analyzer knows none in code that it does not compile.
    pub sure: Vec<Reference>,
}

/// What the other programs have of the name at `place`. `known` are the places of the name that
/// the analyzer has told.
pub(crate) async fn elsewhere(
    remote: SocketAddr,
    root: &Path,
    place: &Reference,
    known: &[Reference],
) -> Vec<Elsewhere> {
    let mut found = Vec::new();
    if place.0.extension().is_none_or(|it| it != "rs") {
        return found;
    }
    let ask = |method, at| ask(remote, root, method, at);
    let declared = ask("textDocument/definition", place.clone()).await;
    let Some(declared) = declared.into_iter().next() else {
        return found;
    };
    // For a module that is its file, and the name is where it is asked for.
    let home = match name_of(&declared) == name_of(place) {
        true => declared.clone(),
        false => place.clone(),
    };
    let (base, Some(name)) = (root.to_path_buf(), name_of(place)) else {
        return found;
    };
    if !home.0.starts_with(&base) {
        return found;
    }
    let programs = tokio::task::spawn_blocking(move || programs(&base, &home, &name));
    let programs = programs.await.unwrap_or_default();
    // `sample` of a trait and `sample` of its `impl` are one name.
    let is_it = |it: &Reference| *it == declared || (it.0 == declared.0 && known.contains(it));
    let mut unasked = Vec::new();
    for program in programs.all {
        // The analyzer can have told of some of its places already.
        let is_partly = known.iter().any(|it| program.files.contains(&it.0));
        let places = program.places.into_iter();
        let places: Vec<_> = places.filter(|it| !known.contains(&it.at)).collect();
        let most = if is_partly { MOST_LEFT } else { MOST_ASKED };
        let sure = places.iter().filter(|it| it.is_sure);
        let sure: Vec<Reference> = sure.map(|it| it.at.clone()).collect();
        let mut places = places.into_iter();
        for it in places.by_ref().take(most) {
            let is_use = it.is_sure || {
                let meant = ask("textDocument/definition", it.ask.clone()).await;
                match it.ask == it.at {
                    true => meant.iter().any(is_it),
                    false => meant
                        .iter()
                        .any(|it| programs.of_trait.as_ref() == Some(it)),
                }
            };
            if is_use {
                let uses = ask("textDocument/references", it.at.clone()).await;
                let at = it.at;
                found.push(Elsewhere { at, uses, sure });
                break;
            }
        }
        unasked.extend(places.next().filter(|_| found.is_empty()));
    }
    if let Some(it) = unasked.first() {
        let file = it.at.0.strip_prefix(root).unwrap_or(&it.at.0);
        let note = format!(
            "Not all places in {} were looked at that can be uses of the name: they are too many",
            file.display()
        );
        let busy = prod_code_protocol::readiness::Busy::early(note);
        crate::session::record_indexing_note(root, &busy);
    }
    found
}

/// The word at a place.
fn name_of((file, line, column): &Reference) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    let line = text.lines().nth(line.checked_sub(1)? as usize)?;
    crate::tools::references::across::name_at(line, *column)
}

/// `edit`, which renames the name at `place`, with what the other programs need.
pub(crate) async fn renamed(
    remote: SocketAddr,
    root: &Path,
    place: &Reference,
    new_name: &str,
    mut edit: Value,
) -> Value {
    if !edit["changes"].is_object() || !edit["documentChanges"].is_null() {
        return edit;
    }
    let known: Vec<Reference> = places(&edit).into_iter().collect();
    for other in elsewhere(remote, root, place, &known).await {
        let Some(mut params) = position(&other.at) else {
            continue;
        };
        params["newName"] = json!(new_name);
        let method = "textDocument/rename";
        let more = crate::tools::execute_lsp_query(remote, root, &other.at.0, method, params);
        if let Ok(more) = more.await {
            add(&mut edit, &more);
        }
        if let Some(name) = name_of(place) {
            add(&mut edit, &written(&other.sure, (&name, new_name)));
        }
    }
    edit
}

/// The edit that puts the new name at the places of the old one.
fn written(places: &[Reference], (old, new): (&str, &str)) -> Value {
    let mut changes = serde_json::Map::new();
    let width = old.encode_utf16().count() as u64;
    for it in places {
        let Some(position) = position(it) else {
            continue;
        };
        let (start, mut end) = (&position["position"], position["position"].clone());
        end["character"] = json!(end["character"].as_u64().unwrap_or(0) + width);
        let change = json!({ "range": { "start": start, "end": end }, "newText": new });
        let uri = position["textDocument"]["uri"].as_str().unwrap_or_default();
        let of_file = changes.entry(uri).or_insert_with(|| json!([]));
        if let Some(it) = of_file.as_array_mut() {
            it.push(change);
        }
    }
    json!({ "changes": changes })
}

/// The places that `method` answers with for the one at `at`.
async fn ask(remote: SocketAddr, root: &Path, method: &str, at: Reference) -> Vec<Reference> {
    let Some(mut params) = position(&at) else {
        return Vec::new();
    };
    params["context"] = json!({ "includeDeclaration": false });
    let answer = crate::tools::execute_lsp_query(remote, root, &at.0, method, params).await;
    let answer = match answer.unwrap_or_default() {
        one @ Value::Object(_) => json!([one]),
        many => many,
    };
    parse_locations(&answer).unwrap_or_default()
}

fn position((file, line, col): &Reference) -> Option<Value> {
    let uri = url::Url::from_file_path(file).ok()?;
    Some(json!({
        "textDocument": { "uri": uri.to_string() },
        "position": { "line": line.saturating_sub(1), "character": col.saturating_sub(1) },
    }))
}

/// Where the changes of `edit` start.
fn places(edit: &Value) -> BTreeSet<Reference> {
    let files = edit["changes"].as_object().into_iter().flatten();
    let all = files.flat_map(|(uri, changes)| {
        let changes = changes.as_array().into_iter().flatten();
        changes.map(move |it| json!({ "uri": uri, "range": it["range"] }))
    });
    let places = parse_locations(&all.collect());
    places.unwrap_or_default().into_iter().collect()
}

/// Adds the changes of `more` that `edit` does not have.
fn add(edit: &mut Value, more: &Value) {
    let known = places(edit);
    for (uri, changes) in more["changes"].as_object().into_iter().flatten() {
        let changes = changes.as_array().into_iter().flatten().filter(|it| {
            let place = json!([{ "uri": uri, "range": it["range"] }]);
            let place = parse_locations(&place).unwrap_or_default();
            place.iter().all(|it| !known.contains(it))
        });
        let changes: Vec<Value> = changes.cloned().collect();
        let files = edit["changes"].as_object_mut();
        let own = files.map(|it| it.entry(uri.clone()).or_insert_with(|| json!([])));
        if let Some(own) = own.and_then(Value::as_array_mut) {
            own.extend(changes);
        }
    }
}
