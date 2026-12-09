/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The overlay type check of a signature change, with a time budget.
//!
//! The check judges the declaration and every caller together and has no limit the tool call can
//! rely on: on a large workspace it can take the whole call and return nothing. A preview does not
//! need it to finish: the planned edits are known, so one whose check ran out of time is returned
//! marked as not type-checked. A write never relies on it (see `SignatureChange::ensure_checked`).

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::diagnostics::types::DiagnosticsReport;

/// How long the overlay check may run, so that the call still answers under the tool-call limit
/// after the references and the structural rewrite took their share.
pub const VALIDATION_BUDGET: Duration = Duration::from_secs(45);

/// The variable that replaces [`VALIDATION_BUDGET`], in milliseconds (tests use it).
pub const VALIDATION_BUDGET_VAR: &str = "PROD_CODE_SIGNATURE_VALIDATION_BUDGET_MS";

fn budget() -> Duration {
    std::env::var(VALIDATION_BUDGET_VAR)
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map_or(VALIDATION_BUDGET, Duration::from_millis)
}

/// [`crate::diagnostics::validate_texts`] within the budget. `Ok(Err(note))` is a check that did
/// not finish; the note says so. An error of the check itself is still an error.
pub async fn validate_bounded(
    remote: SocketAddr,
    root: &Path,
    edits: &[(PathBuf, String)],
    callers: &[PathBuf],
) -> anyhow::Result<Result<Vec<DiagnosticsReport>, String>> {
    let limit = budget();
    let run = crate::diagnostics::validate_texts(remote, root, edits, callers);
    match tokio::time::timeout(limit, run).await {
        Ok(reports) => Ok(Ok(reports?)),
        Err(_) => Ok(Err(format!(
            "the type check of the planned edits did not finish within {:.1}s",
            limit.as_secs_f64()
        ))),
    }
}
