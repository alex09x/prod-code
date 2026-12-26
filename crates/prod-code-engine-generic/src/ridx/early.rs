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
use prod_code_protocol::readiness::{BUSY_MEMBER, READING_ANY, READING_MEMBER, is_empty_answer};
use serde_json::Value;
use std::time::Duration;

use crate::engine::GenericLspEngine;

use super::lacking::{COMPARED_WITHIN, lacking};
use super::{coverage, declares_pending_changes};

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

/// Whether the client says that nothing is written from the answer.
pub(crate) fn only_reads(params: &Value) -> bool {
    params[READING_MEMBER] == READING_ANY || params[READING_MEMBER] == true
}

/// Whether the index can know in a few seconds what `answer` does not. A search has read the text
/// of the changed files, so an item that it does not list is not in them.
fn is_worth_a_wait(answer: &Value, params: &Value, any: bool) -> bool {
    let is_search = params["query"].is_string() && answer["result"].is_array();
    answer.get("error").is_some() || (!any && !is_search && is_empty_answer(answer))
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
        let Some(status) = self.ridx_status_of_now().await else {
            return Ok(Early::Wait(None));
        };
        let Some(lacks) = lacking(&status) else {
            return Ok(Early::Wait(Some(status)));
        };
        let any = params[READING_MEMBER] == READING_ANY;
        // How many files changed is not known before the server has compared them.
        let is_few = lacks.comparing.is_none() && lacks.files.len() <= SEARCHED_FILES;
        let is_searched = !any || params["query"].is_null() || is_few;
        let Some(note) = lacks.note().filter(|_| is_searched) else {
            return Ok(Early::Wait(Some(status)));
        };
        let mut answer = self.ask(method, params, timeout).await?;
        // Nothing is on its way after a run that failed.
        if lacks.failure.is_none() && is_worth_a_wait(&answer, params, any) {
            return Ok(Early::Wait(Some(status)));
        }
        let note = coverage::note_for(method, &status, Some(note));
        answer[BUSY_MEMBER] = serde_json::to_value(note)?;
        Ok(Early::Answer(answer))
    }

    /// `ridx/status` for a question that does not wait long. A server that has just started compares
    /// its index with the files first, which is over in a moment when nothing changed.
    pub(super) async fn ridx_status_of_now(&self) -> Option<Value> {
        let limit = self.config.index_wait.min(STATUS_WAIT);
        let compared_within = self.config.index_wait.min(COMPARED_WITHIN);
        loop {
            let status = self.ridx_status_with_changes(limit);
            let status = tokio::time::timeout(limit, status).await.ok()?.ok()?;
            let lacks = lacking(&status).filter(|lacks| lacks.files.is_empty());
            let since = lacks.and_then(|lacks| lacks.comparing);
            let left = since.and_then(|since| compared_within.checked_sub(since));
            match left.filter(|left| !left.is_zero()) {
                Some(left) => tokio::time::sleep(left.min(Duration::from_millis(50))).await,
                None => return Some(status),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nothing_is_worth_a_wait_where_the_text_does_not_tell() {
        let (place, search) = (json!({}), json!({ "query": "run" }));
        for some in [
            json!([{ "uri": "file:///a.rs" }]),
            json!({ "uri": "file:///a.rs" }),
        ] {
            assert!(!is_worth_a_wait(&json!({ "result": some }), &place, false));
        }
        for nothing in [json!({ "result": null }), json!({ "result": [] })] {
            assert!(is_worth_a_wait(&nothing, &place, false), "{nothing}");
            assert!(!is_worth_a_wait(&nothing, &place, true), "{nothing}");
        }
        assert!(!is_worth_a_wait(&json!({ "result": [] }), &search, false));
        let failed = json!({ "error": { "code": -32803 } });
        for (params, any) in [(&place, false), (&place, true), (&search, true)] {
            assert!(is_worth_a_wait(&failed, params, any));
        }
    }
}
