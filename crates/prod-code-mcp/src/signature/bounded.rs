/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The structural call-site rewrite with a time budget.
//!
//! The rewrite is a workspace-wide search-and-replace with no limit of its own; on a function
//! with many parameters it can run for minutes and take the whole tool call with it. The change
//! does not need it: the references the analyzer lists are enough to rewrite the calls, so a
//! rewrite that is late or fails is given up and the reference-driven rewrite takes over.

use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use crate::signature::references::structural_replace;

/// How long the structural rewrite may run, well under the tool-call limit.
pub const STRUCTURAL_BUDGET: Duration = Duration::from_secs(30);

/// The variable that replaces [`STRUCTURAL_BUDGET`], in milliseconds (tests use it).
pub const BUDGET_VAR: &str = "PROD_CODE_SIGNATURE_STRUCTURAL_BUDGET_MS";

fn budget() -> Duration {
    std::env::var(BUDGET_VAR)
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map_or(STRUCTURAL_BUDGET, Duration::from_millis)
}

/// [`structural_replace`] within the budget. The error is the sentence for the result: why the
/// rewrite was given up.
pub async fn structural_replace_bounded(
    remote: SocketAddr,
    root: &Path,
    context: &Path,
    rule: &str,
) -> Result<serde_json::Value, String> {
    let limit = budget();
    match tokio::time::timeout(limit, structural_replace(remote, root, context, rule)).await {
        Ok(Ok(edit)) => Ok(edit),
        Ok(Err(err)) if format!("{err:#}").to_lowercase().contains("method not found") => {
            Err("this analyzer does not implement prodCode/structuralReplace. Call sites were rewritten from the analyzer's references. Check macro arguments and trait implementations below".into())
        }
        Ok(Err(err)) => Err(format!(
            "the structural rewrite failed ({err}); rewritten from the analyzer's references"
        )),
        Err(_) => Err(format!(
            "the structural rewrite did not answer within {:.1}s; rewritten from the analyzer's \
             references",
            limit.as_secs_f64()
        )),
    }
}
