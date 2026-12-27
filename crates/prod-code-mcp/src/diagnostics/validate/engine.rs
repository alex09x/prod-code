/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use anyhow::Result;
use std::collections::{BTreeSet, HashMap};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use crate::diagnostics::annotate::annotate_missing_symbols;
use crate::diagnostics::carried::set_aside_carried;
use crate::diagnostics::filter::{
    refuse_unchecked, removed_names, set_aside_derive_expansions, set_aside_preexisting,
    symbol_identities,
};
use crate::diagnostics::parse::parse_items;
use crate::diagnostics::platform::{
    platform_excluded_report, platform_exclusion_reason, reconcile_swift_cross_target_diagnostics,
};
use crate::diagnostics::reexport::{
    display, resolved_tokens, suppress_used_public_reexport_warnings,
};
use crate::diagnostics::types::DiagnosticsReport;
use crate::session::LspSession;

use super::baseline::{Before, as_edited, close, open_texts};
use super::budget::{ValidationBudget, incomplete_report};
use super::unreached::Unreached;

pub(super) async fn validate_texts_single_engine(
    remote: SocketAddr,
    root: &Path,
    edits: &[(PathBuf, String)],
    also_check: &[PathBuf],
    also_texts: &[String],
    moved: &[(PathBuf, PathBuf)],
    budget: &ValidationBudget,
) -> Result<Vec<DiagnosticsReport>> {
    let hint = edits
        .first()
        .map(|(file, _)| file.as_path())
        .or_else(|| also_check.first().map(|p| p.as_path()));
    let unavailable = |err: &anyhow::Error| {
        edits
            .iter()
            .map(|(f, _)| f)
            .chain(also_check)
            .map(|file| incomplete_report(&display(root, file), &err.to_string()))
            .collect()
    };
    let mut baselines: HashMap<String, (DiagnosticsReport, String)> = HashMap::new();
    let mut order: Vec<usize> = (0..edits.len()).collect();
    order.sort_by_key(|&i| !crate::lang::is_header(&edits[i].0));
    // New nested modules must exist before their parent re-export is analyzed.
    let mut rust_order: Vec<usize> = order
        .iter()
        .copied()
        .filter(|&i| edits[i].0.extension().and_then(|ext| ext.to_str()) == Some("rs"))
        .collect();
    rust_order.sort_by_key(|&i| {
        let file = &edits[i].0;
        let is_module_root = matches!(
            file.file_name().and_then(|name| name.to_str()),
            Some("lib.rs" | "main.rs" | "mod.rs")
        );
        std::cmp::Reverse(
            file.components()
                .count()
                .saturating_sub(usize::from(is_module_root)),
        )
    });
    let mut rust_order = rust_order.into_iter();
    for i in &mut order {
        if edits[*i].0.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            *i = rust_order
                .next()
                .expect("one Rust edit per Rust order slot");
        }
    }

    let mut before_symbols = Vec::with_capacity(order.len());
    let before = Before::new(root, edits, also_check, moved);
    // Rust Intelligence compiles the package for the diagnostics of a text, which can take a
    // minute in a large one. The proposal goes first, and the text before it is compiled only
    // when there is something to compare with it (#2373).
    let baseline_last = edits
        .iter()
        .map(|(file, _)| file)
        .chain(also_check)
        .all(|file| file.extension().and_then(|ext| ext.to_str()) == Some("rs"));
    {
        // Install the entire before-state first: a baseline queried against another
        // file's already-written proposal would otherwise hide cross-file errors.
        let mut checkout = match before.open(remote, root, hint, budget).await {
            Ok(session) => session,
            Err(err) => return Ok(unavailable(&err)),
        };
        let baseline_budget = budget.baseline();
        if !baseline_last {
            baselines = before
                .diagnostics(&mut checkout, root, &baseline_budget, |_| true)
                .await?;
        }
        for &i in &order {
            let file = &edits[i].0;
            let symbols = if before.texts[i].is_some() {
                let uri = checkout.uri_for(before.files[i])?;
                baseline_budget
                    .query(
                        &mut checkout,
                        file,
                        "textDocument/documentSymbol",
                        serde_json::json!({"textDocument": {"uri": uri}}),
                        budget.auxiliary,
                    )
                    .await
                    .map(|r| symbol_identities(&r))
                    .unwrap_or_default()
            } else {
                BTreeSet::new()
            };
            before_symbols.push(symbols);
        }
        close(checkout, "baseline", budget).await;
    }

    let session = budget
        .run(
            budget.session,
            "opening proposal session",
            LspSession::open_for_validation(remote, root, hint),
        )
        .await;
    let mut session = match session {
        Ok(session) => session,
        Err(err) => return Ok(unavailable(&err)),
    };
    let mut sources = HashMap::new();
    let mut proposed = Vec::with_capacity(order.len());
    for &i in &order {
        let (file, text) = &edits[i];
        let uri = match budget
            .run(
                budget.auxiliary,
                "opening proposed text",
                session.open_text(file, text),
            )
            .await
        {
            Ok(uri) => uri,
            // A partial overlay is not a valid proposal. Drop the connection and fail every
            // file closed rather than checking callers against missing edits.
            Err(err) => return Ok(unavailable(&err)),
        };
        sources.insert(display(root, file), text.clone());
        proposed.push((i, file.clone(), uri));
    }
    let also_texts = also_check.iter().zip(also_texts);
    let also_texts = also_texts.map(|(file, text)| as_edited(file, text));
    let also_texts: Vec<String> = also_texts.collect();
    // Opening also_check later can invalidate a snapshot of an edited file. Apply every
    // document write before starting any proposal query.
    for (file, text) in also_check.iter().zip(&also_texts) {
        if !edits.iter().any(|(edited, _)| edited == file)
            && let Err(err) = budget
                .run(
                    budget.auxiliary,
                    "opening checked caller",
                    session.open_text(file, text),
                )
                .await
        {
            return Ok(unavailable(&err));
        }
        sources
            .entry(display(root, file))
            .or_insert_with(|| text.clone());
    }

    let mut missing = Vec::new();
    for ((_, file, uri), before) in proposed.iter().zip(before_symbols) {
        if let Ok(after) = budget
            .query(
                &mut session,
                file,
                "textDocument/documentSymbol",
                serde_json::json!({"textDocument": {"uri": uri}}),
                budget.auxiliary,
            )
            .await
        {
            for name in removed_names(&before, &symbol_identities(&after)) {
                missing.push((name, display(root, file)));
            }
        }
    }

    // Queries run in caller order; every failure becomes a file-specific unsuccessful
    // report. The same deadline covers edited files and unchanged callers.
    let mut reports = Vec::with_capacity(edits.len() + also_check.len());
    let mut checked = Vec::with_capacity(reports.capacity());
    let mut unreached = Unreached::new(root);
    for file in edits.iter().map(|(f, _)| f).chain(also_check) {
        let shown = display(root, file);
        let cap = budget.diagnostic_for(file);
        let result = unreached.diagnostics(&mut session, file, (budget, cap));
        let result = match result.await {
            Ok(result) => result,
            Err(err) => {
                reports.push(match platform_exclusion_reason(file, &err) {
                    Some(reason) => platform_excluded_report(&shown, &reason),
                    None => incomplete_report(&shown, &err.to_string()),
                });
                budget.completed(1);
                continue;
            }
        };
        checked.push(reports.len());
        reports.push(parse_items(&shown, &result));
        budget.completed(1);
    }
    // Without this evidence the errors a file had before are reported with the new ones.
    let matters = |i: usize| match budget.with_warnings {
        true => !reports[i].items.is_empty(),
        false => reports[i].errors > 0,
    };
    if baseline_last && checked.iter().any(|&i| matters(i)) {
        close(session, "proposal", budget).await;
        let edited = |file: &Path| edits.iter().any(|(edit, _)| edit == file);
        // The lines of an edited file can stand in another one now, with the errors that they had.
        let is_wanted = |file: &Path| {
            let shown = display(root, file);
            let mut own = checked.iter().filter(|&&i| reports[i].file == shown);
            edited(file) || own.any(|&i| matters(i))
        };
        if let Ok(mut checkout) = before.open(remote, root, hint, budget).await {
            baselines = before
                .diagnostics(&mut checkout, root, &budget.baseline(), is_wanted)
                .await?;
            close(checkout, "baseline", budget).await;
        }
        let proposal = order.iter().map(|&i| (&edits[i].0, &edits[i].1));
        let callers = also_check.iter().zip(&also_texts);
        let texts = proposal
            .chain(callers.filter(|(file, _)| !edited(file)))
            .filter(|(file, _)| !unreached.has(file))
            .map(|(file, text)| (file.as_path(), text.as_str()));
        session = match open_texts(remote, root, hint, budget, "proposal", texts).await {
            Ok(session) => session,
            Err(err) => return Ok(unavailable(&err)),
        };
    }
    super::created_modules::recheck(remote, root, edits, &mut reports, budget).await;
    for i in checked {
        let report = &mut reports[i];
        if let Some(text) = sources.get(&report.file) {
            if let Some((before, before_text)) = baselines.get(&report.file) {
                set_aside_preexisting(report, text, before, before_text);
            }
            set_aside_derive_expansions(report, text);
        }
        refuse_unchecked(report);
    }
    // Lines a move carries into another file keep the errors they had before it (#2038).
    set_aside_carried(&mut reports, &sources, &baselines);
    let _ = budget
        .run(budget.auxiliary, "checking re-exports", async {
            suppress_used_public_reexport_warnings(
                &mut session,
                root,
                edits.len(),
                &mut reports,
                &sources,
            )
            .await;
            Ok(())
        })
        .await;
    // What the definition check found before its deadline or a failed request still counts,
    // and the tokens it did not reach are warned about as unresolved, with a note that the
    // check was cut short (#1465).
    let mut resolved = BTreeSet::new();
    let complete = budget
        .run(budget.auxiliary, "resolving moved symbols", async {
            Ok(resolved_tokens(
                &mut session,
                root,
                &reports,
                &sources,
                &missing,
                &mut resolved,
            )
            .await)
        })
        .await
        .unwrap_or(false);
    annotate_missing_symbols(&mut reports, &sources, &missing, &resolved);
    if !complete {
        crate::diagnostics::annotate::mark_unfinished_resolution(&mut reports);
    }
    close(session, "proposal", budget).await;
    let _ = budget
        .run(budget.auxiliary, "checking Swift target", async {
            reconcile_swift_cross_target_diagnostics(remote, root, edits, &mut reports).await
        })
        .await;
    Ok(reports)
}
