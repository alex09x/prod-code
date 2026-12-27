/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Texts that the compiler never gets to, as a crate that their target needs does not compile. While
//! one of them is open, Rust Intelligence 0.6.0 has no answer for any other text either.

use anyhow::Result;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::budget::ValidationBudget;
use crate::session::LspSession;

/// How the node tells of such files.
const SIGN: &str = "the compiler does not get to ";
/// The same of the file that was asked for.
pub(super) const UNREACHED: &str = "the compiler does not get to this file";

/// These files of a checkout, each with the reason.
pub(super) struct Unreached<'u> {
    root: &'u Path,
    known: BTreeMap<PathBuf, String>,
}

impl<'u> Unreached<'u> {
    pub(super) fn new(root: &'u Path) -> Self {
        Self {
            root,
            known: BTreeMap::new(),
        }
    }

    pub(super) fn has(&self, file: &Path) -> bool {
        self.known.contains_key(&self.root.join(file))
    }

    /// The diagnostics of `file` in the session. A text that keeps the others from an answer is taken
    /// back, and has none itself.
    pub(super) async fn diagnostics(
        &mut self,
        session: &mut LspSession,
        file: &Path,
        (budget, cap): (&ValidationBudget, Duration),
    ) -> Result<Value> {
        let uri = session.uri_for(file)?;
        loop {
            if let Some(why) = self.known.get(&self.root.join(file)) {
                anyhow::bail!("{why}");
            }
            let params = serde_json::json!({ "textDocument": { "uri": uri } });
            let method = "textDocument/diagnostic";
            let answer = budget.query(session, file, method, params, cap).await;
            let Err(error) = answer else { return answer };
            let mut is_any = false;
            for (other, why) in waited_for(&format!("{error:#}")) {
                if session.close_text(&other).await? {
                    self.known.insert(self.root.join(other), why);
                    is_any = true;
                }
            }
            if !is_any {
                return Err(error);
            }
        }
    }
}

/// The files below the checkout for which the compiler lets the asked one wait, with the reason for
/// each: "the index has no data for the test `t` of shop (shop does not compile), and the compiler
/// does not get to tests/t.rs; no text has an answer while that is open".
fn waited_for(error: &str) -> Vec<(PathBuf, String)> {
    let Some((before, behind)) = error.rsplit_once(SIGN) else {
        return Vec::new();
    };
    let Some((files, _)) = behind.split_once("; no text has an answer") else {
        return Vec::new();
    };
    let start = before.rfind("the index has no data for").unwrap_or(0);
    let why = format!("{}{UNREACHED}", &before[start..]);
    let files = files.split(", ").map(PathBuf::from);
    files.map(|it| (it, why.clone())).collect()
}

#[cfg(test)]
mod tests {
    use super::super::batch::validate_texts;
    use prod_code_testkit::{ScriptedGateway, Workspace, answers};
    use serde_json::json;
    use std::sync::Mutex;

    #[test]
    fn the_node_names_the_files_that_are_in_the_way() {
        let error = "textDocument/diagnostic failed: ridx has no diagnostics for version 1 of a.rs: \
                     the index has no data for the test `t` of shop (shop does not compile), and the \
                     compiler does not get to tests/t.rs, tests/u.rs; no text has an answer while \
                     that is open";
        let found = super::waited_for(error);
        let files: Vec<_> = found.iter().map(|(it, _)| it.to_str().unwrap()).collect();
        assert_eq!(files, ["tests/t.rs", "tests/u.rs"]);
        assert_eq!(
            found[0].1,
            "the index has no data for the test `t` of shop (shop does not compile), and the \
             compiler does not get to this file"
        );
        let own = "no data for the test `t` of shop, and the compiler does not get to this file";
        assert!(super::waited_for(own).is_empty());
    }

    /// The library was not checked because of the test, and the check took as long as it might.
    #[tokio::test]
    async fn a_text_in_the_way_of_the_others_is_taken_back() {
        let ws = Workspace::new(&[
            ("Cargo.toml", "[package]\nname = \"shop\"\n"),
            ("src/lib.rs", "pub fn a() {}\n"),
            ("tests/t.rs", "fn b() {}\n"),
        ]);
        let open: Mutex<Vec<String>> = Mutex::default();
        let gateway = ScriptedGateway::start(move |method, params| {
            let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
            let mut open = open.lock().unwrap();
            match method {
                "textDocument/didOpen" => open.push(uri.to_string()),
                "textDocument/didClose" => open.retain(|it| it != uri),
                "textDocument/diagnostic" if open.iter().any(|it| it.ends_with("t.rs")) => {
                    let what = match uri.ends_with("t.rs") {
                        true => "this file",
                        false => "tests/t.rs; no text has an answer while that is open",
                    };
                    return answers::failure(&format!(
                        "the index has no data for the test `t` of shop (shop does not compile), \
                         and the compiler does not get to {what}"
                    ));
                }
                "textDocument/diagnostic" => {
                    let start = json!({ "line": 0, "character": 0 });
                    let item = json!({ "range": { "start": start, "end": start }, "severity": 1,
                        "code": "E0425", "message": "of the library" });
                    return json!({ "kind": "full", "items": [item] });
                }
                _ => {}
            }
            json!([])
        })
        .await;
        let edits = [
            ("src/lib.rs", "pub fn c() {}\n"),
            ("tests/t.rs", "fn d() {}\n"),
        ];
        let edits = edits.map(|(file, text)| (ws.path(file), text.to_string()));
        let reports = validate_texts(gateway.addr(), &ws.root(), &edits, &[]).await;
        let reports = reports.expect("the library vouches for the test");
        assert_eq!(reports[0].items[0].message, "of the library");
        let why = reports[1].is_platform_excluded();
        assert!(
            why.is_some_and(|it| it.starts_with("not checked")),
            "{why:?}"
        );
    }
}
