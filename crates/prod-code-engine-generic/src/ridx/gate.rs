/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The wait of a question for a ridx index that covers the latest changes.

use anyhow::{Result, anyhow};
use prod_code_protocol::readiness::Busy;
use serde_json::Value;
use std::time::Duration;

use crate::engine::GenericLspEngine;

use super::lacking::{goes_by_text, note_of_failure, note_without_index};
use super::unwaited::is_unwaited;
use super::{
    coverage, declares_pending_changes, declares_status, index_behind, index_failure,
    loaded_index_busy, may_answer_from_loaded_index, start, status,
};

impl GenericLspEngine {
    /// For Rust Intelligence after it has reported its index ready: an error when `ridx/status`
    /// shows a root whose index failed or is not built. The progress `end` is sent for a failed
    /// build too, and an older index may still answer, so the end alone does not make an index
    /// answer final.
    ///
    /// A root being rebuilt, or with reported changes not indexed yet, is waited for (up to the
    /// index wait): a question asked right after a sync or a command wrote a file must not be
    /// answered from the index of the files before it. When the wait ends and every root has a
    /// loaded index, a read-only question (`method`) is answered from it with the note returned
    /// here, which marks the answer not final; a rebuild that outlasts every wait no longer
    /// refuses navigation for as long as edits keep coming (#2101).
    ///
    /// A current index that lacks targets gives a note for a question about uses (#2411), and one
    /// that has an older text of some files for each that goes by types.
    ///
    /// After a run that failed there is nothing to wait for. Who may be answered from the loaded
    /// index is answered at once, and the note says why it failed.
    ///
    /// The answer to a question that `only_reads` can come from the loaded index too, if ridx goes
    /// by the text of the changed files. `seen` is a `ridx/status` read just now, if the caller
    /// has one.
    pub(crate) async fn ridx_index_gate(
        &self,
        method: &str,
        only_reads: bool,
        mut seen: Option<Value>,
    ) -> Result<Option<Busy>> {
        if !self.caps_satisfy(declares_status).await {
            // A server configured as ridx that declares no status at all (0.3.8) cannot say
            // whether its index is current either.
            if self.config.is_ridx() {
                anyhow::bail!(
                    "this ridx does not report whether its index covers the latest changes \
                     (ridx/status 2); upgrade Rust Intelligence"
                );
            }
            return Ok(None);
        }
        if !self.caps_satisfy(declares_pending_changes).await {
            anyhow::bail!(
                "this ridx does not report whether its index covers the latest changes \
                 (ridx/status 2), so an answer could come from files as they were before; \
                 upgrade Rust Intelligence"
            );
        }
        // One deadline bounds the whole wait: every status request and every pause gets only
        // what is left of it.
        let wait = status::gate_wait(method, self.config.index_wait);
        let deadline = tokio::time::Instant::now() + wait;
        let behind_after = |behind: String| {
            anyhow!(
                "{behind}, still after {:.1}s; ask again in a minute. code_outline, code_grep \
                 and code_exec do not need the index and work meanwhile",
                wait.as_secs_f64()
            )
        };
        let mut last = "the ridx index did not prove current".to_string();
        let mut last_status: Option<Value> = None;
        let mut attempted = false;
        let mut started: Vec<String> = Vec::new();
        let mut started_at = tokio::time::Instant::now();
        let may_answer = |status: &Value| {
            may_answer_from_loaded_index(method) || (only_reads && goes_by_text(status))
        };
        // The wait is over: a read-only question is answered from the loaded index, marked not
        // final, when there is one; anything else is refused with how far the index got.
        let at_deadline = |last: String, last_status: Option<Value>| {
            let status = last_status.filter(may_answer);
            match status.and_then(|status| loaded_index_busy(&status, wait)) {
                Some(busy) => Ok(Some(busy)),
                None => Err(behind_after(last)),
            }
        };
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                return at_deadline(last, last_status);
            }
            let status = match seen.take() {
                Some(status) => status,
                None => {
                    // The longer limit is that of the request. With the same one it failed first
                    // at times, and the question was refused with "Timeout waiting for
                    // ridx/status".
                    let status = self.ridx_status_with_changes(left + Duration::from_secs(1));
                    match tokio::time::timeout(left, status).await {
                        Ok(status) => status?,
                        Err(_) => return at_deadline(last, last_status),
                    }
                }
            };
            if let Some(reason) = index_failure(&status) {
                if status::is_loaded(&status) && may_answer(&status) {
                    let note = note_of_failure(&reason);
                    return Ok(coverage::note_for(method, &status, Some(note)));
                }
                if is_unwaited(method) {
                    // Without an index ridx goes by the text.
                    return Ok(Some(Busy::early(note_without_index(&reason))));
                }
                anyhow::bail!("{reason}. Fix that first: an answer would not be final");
            }
            // A root no build is running for never becomes indexed by waiting: the first
            // question for it starts the build, once per question.
            if !attempted && !start::idle_unbuilt_roots(&status).is_empty() {
                attempted = true;
                let result = self.start_idle_indexes(&status).await;
                if let Err(error) = &result {
                    tracing::warn!("could not start the ridx index of an idle root: {error:#}");
                }
                started = result.unwrap_or_default();
                started_at = tokio::time::Instant::now();
            }
            // The message follows the current state, not the start: a root that moved on, or
            // that is still idle after the grace, is no longer "just started".
            started = start::still_idle(&started, &status);
            if started_at.elapsed() >= start::START_GRACE {
                started.clear();
            }
            let Some(behind) = index_behind(&status, &started) else {
                return Ok(coverage::note_for(method, &status, None));
            };
            last = behind;
            last_status = Some(status);
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            tokio::time::sleep(left.min(Duration::from_millis(100))).await;
        }
    }
}
