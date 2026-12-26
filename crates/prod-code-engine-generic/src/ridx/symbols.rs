/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A search by name that finds functions too.
//!
//! ridx answers `workspace/symbol` as rust-analyzer does: with types and crates, and with the
//! rest only when none of these matches. A match needs no more than the letters in their order,
//! so `platform` gave the crate `rustls_platform_verifier` and left the function `platform` out.
//! In prod-code itself 1068 of 8756 function names were not found. A path (`::platform`) is
//! searched among all kinds, and has 962 of them. Since 0.6.0 ridx lists the items of the name
//! first itself, and is not asked twice.
//!
//! Only functions, constants and statics are added. A variant or a field that has the name of a
//! type would be a second owner of what is looked up as `Type::member`.

use anyhow::Result;
use serde_json::Value;
use std::time::Duration;
use url::Url;

use crate::engine::GenericLspEngine;

/// Methods, functions, statics and constants, as LSP numbers them.
const ADDED: [u64; 4] = [6, 12, 13, 14];

/// Whether a search lists the items of the name itself. It does since 0.6.0, which is told by an
/// option that came with it.
fn lists_items_of_the_name(capabilities: &Value) -> bool {
    super::level(
        capabilities,
        "/experimental/ridx/initializationOptions/checkOnSave",
    ) >= 1
}

/// The name that a search for symbols asks for: not a path, not a part of the dependencies.
fn searched_name<'a>(method: &str, params: &'a Value) -> Option<&'a str> {
    let name = params.get("query")?.as_str()?.trim();
    let is_name = |c: char| c.is_alphanumeric() || c == '_';
    let one = !name.is_empty() && name.chars().all(is_name) && params.get("searchScope").is_none();
    (method == "workspace/symbol" && one).then_some(name)
}

/// Adds the items below `root` that are called `name` to `found`, behind those that it has of this
/// name and in front of the others.
fn add_named(found: &mut Vec<Value>, by_path: Vec<Value>, name: &str, root: &str) {
    let place = |symbol: &Value| {
        let location = &symbol["location"];
        (location["uri"].clone(), location["range"]["start"].clone())
    };
    let known: Vec<_> = found.iter().map(place).collect();
    let missing = by_path.into_iter().filter(|symbol| {
        let below = |uri: &str| uri.starts_with(root);
        symbol["name"] == name
            && symbol["kind"]
                .as_u64()
                .is_some_and(|kind| ADDED.contains(&kind))
            && symbol["location"]["uri"].as_str().is_some_and(below)
            && !known.contains(&place(symbol))
    });
    let missing: Vec<Value> = missing.collect();
    found.sort_by_key(|symbol| symbol["name"] != name);
    let of_the_name = found.partition_point(|symbol| symbol["name"] == name);
    found.splice(of_the_name..of_the_name, missing);
}

impl GenericLspEngine {
    /// The server's answer, and for a search by name the functions that it leaves out.
    pub(crate) async fn ask(
        &self,
        method: &str,
        params: &Value,
        timeout: Duration,
    ) -> Result<Value> {
        let mut answer = self.exchange(method, params, timeout).await?;
        if self.config.is_ridx() {
            self.name_files_below_the_root(&mut answer);
        }
        let name = searched_name(method, params).filter(|_| self.config.is_ridx());
        let root = Url::from_directory_path(&self.workspace_root);
        if let (Some(name), Ok(root)) = (name, root)
            && !self.caps_satisfy(lists_items_of_the_name).await
            && let Some(found) = answer.get_mut("result").and_then(Value::as_array_mut)
        {
            let mut path = params.clone();
            path["query"] = format!("::{name}").into();
            // Without a second answer the first one is what there is.
            if let Ok(mut more) = self.exchange(method, &path, timeout).await
                && let Value::Array(more) = more["result"].take()
            {
                add_named(found, more, name, root.as_str());
            }
        }
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_search_for_one_name_is_asked_twice() {
        let search = |params: Value| searched_name("workspace/symbol", &params).map(str::to_string);
        assert_eq!(search(json!({ "query": " run " })).as_deref(), Some("run"));
        assert_eq!(
            search(json!({ "query": "Größe_2" })).as_deref(),
            Some("Größe_2")
        );
        for query in ["", "a::run", "run()", "two words", "run#"] {
            assert_eq!(search(json!({ "query": query })), None, "{query}");
        }
        let dependencies = json!({ "query": "run", "searchScope": "dependencies" });
        assert_eq!(search(dependencies), None);
        assert_eq!(search(json!({})), None);
        assert_eq!(
            searched_name("textDocument/hover", &json!({ "query": "run" })),
            None
        );
    }

    #[test]
    fn functions_of_the_name_come_behind_its_types_and_once() {
        let symbol = |name: &str, kind: u64, file: &str, line: u64| {
            json!({ "name": name, "kind": kind, "location": { "uri": format!("file://{file}"),
                "range": { "start": { "line": line, "character": 3 }, "end": {} } } })
        };
        let runner = symbol("Runner", 23, "/w/a.rs", 1);
        let known = symbol("run", 23, "/w/a.rs", 5);
        let (function, method) = (
            symbol("run", 12, "/w/b.rs", 1),
            symbol("run", 6, "/w/b.rs", 9),
        );
        let by_path = vec![
            function.clone(),
            known.clone(),
            symbol("running", 12, "/w/b.rs", 2),
            symbol("run", 2, "/w/lib.rs", 1),
            symbol("run", 22, "/w/lib.rs", 2),
            symbol("run", 8, "/w/lib.rs", 3),
            symbol("run", 6, "/registry/c.rs", 1),
            method.clone(),
        ];
        let mut found = vec![runner.clone(), known.clone()];
        add_named(&mut found, by_path, "run", "file:///w/");
        assert_eq!(found, [known, function, method, runner]);
    }
}
