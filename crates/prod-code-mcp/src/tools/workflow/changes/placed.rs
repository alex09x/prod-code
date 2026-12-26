/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The edits of a preview brought to one form: spans of files with a known content. Symbols are
//! looked up and refactorings are run here, before the change set is put together.

use super::code::Code;
use super::engine;
use super::handle::{Handle, HandleEdit, HandleOp};
use super::outline::Outline;
use super::request::{Edit, Requested};
use super::spans::{Snapshot, Span};
use super::symbol::{SymbolEdit, SymbolOp};
use super::{Change, MAX_EDITS, paths};
use crate::cluster::PlacementStore;
use crate::tools::symbols::{resolve_symbol, resolve_symbol_or_module};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::Path;

/// An edit placed in the content it was worked out for.
#[derive(Debug)]
pub(in super::super) enum Placed {
    /// Placed when the change set is put together, against the files as they are then.
    Text(Edit),
    Spans {
        path: String,
        base_sha256: String,
        spans: Vec<Span>,
    },
    Move {
        path: String,
        to: String,
        base_sha256: String,
        spans: Vec<Span>,
    },
    Create {
        path: String,
        text: String,
    },
    Delete {
        path: String,
        base_sha256: String,
    },
}

impl Placed {
    /// The bytes of text the edit carries, for the size limit of a request.
    pub(super) fn text_bytes(&self) -> usize {
        match self {
            Self::Text(edit) => edit.text_bytes(),
            Self::Spans { spans, .. } | Self::Move { spans, .. } => {
                spans.iter().map(|span| span.text.len()).sum()
            }
            Self::Create { text, .. } => text.len(),
            Self::Delete { .. } => 0,
        }
    }
}

/// Where the language servers are asked.
pub(in super::super) struct Servers<'a> {
    pub placement: &'a PlacementStore,
    pub remote: SocketAddr,
}

/// `edits` in their order. Without `servers` an edit that needs one is refused.
pub(super) async fn place(
    servers: Option<&Servers<'_>>,
    root: &Path,
    edits: &[Value],
) -> Result<(Vec<Placed>, Vec<String>)> {
    let root = paths::resolve_root(root)?;
    ensure!(
        edits.len() <= MAX_EDITS,
        "a preview has at most {MAX_EDITS} edits, got {}",
        edits.len()
    );
    let mut placed = Vec::new();
    let mut warnings = Vec::new();
    for (index, value) in edits.iter().enumerate() {
        let at = || format!("edits[{index}]");
        let need = || servers.context("this edit needs a language server");
        match Requested::parse(value, index)? {
            Requested::Text(edit) => placed.push(Placed::Text(edit)),
            Requested::Handle(edit) => placed.push(by_handle(&root, &edit).with_context(at)?),
            Requested::Import(edit) => {
                placed.push(in_file(&root, &edit.path, |code| edit.spans(code)).with_context(at)?);
            }
            Requested::Symbol(edit) => {
                placed.push(by_symbol(need()?, &root, &edit).await.with_context(at)?);
            }
            Requested::Refactor(edit) => {
                let done = engine::run(need()?, &root, &edit).await.with_context(at)?;
                placed.extend(done.placed);
                warnings.extend(done.warning);
            }
        }
    }
    Ok((placed, warnings))
}

fn in_file(
    root: &Path,
    raw_path: &str,
    spans: impl FnOnce(&Code) -> Result<Vec<Span>>,
) -> Result<Placed> {
    let file = Change::existing(root, raw_path)?;
    let source = file.text()?;
    let spans = spans(&Code::new(&file.path, source)?)?;
    Ok(adapted(&file, spans))
}

/// The spans with the file's own line endings.
fn adapted(file: &Change, mut spans: Vec<Span>) -> Placed {
    let snapshot = Snapshot::new(&file.path, file.before.as_deref().unwrap_or_default());
    for span in &mut spans {
        span.text = snapshot.adapt(&span.text).into_owned();
    }
    Placed::Spans {
        path: file.path.clone(),
        base_sha256: file.base_sha256().unwrap_or_default(),
        spans,
    }
}

fn by_handle(root: &Path, edit: &HandleEdit) -> Result<Placed> {
    let handle = Handle::parse(&edit.handle)?;
    let file = handle.open(root)?;
    let snapshot = Snapshot::new(&file.path, file.text()?);
    let at = snapshot.lines(handle.range)?;
    let whole_lines = handle.range.start_character.is_none();
    ensure!(
        edit.op == HandleOp::Delete || !edit.text.is_empty(),
        "`text` is missing"
    );
    let line = |text: &str| match whole_lines && !text.ends_with('\n') {
        true => format!("{text}\n"),
        false => text.to_string(),
    };
    let span = match edit.op {
        HandleOp::Replace => snapshot.replace_lines(handle.range, &edit.text)?,
        HandleOp::Delete => Span {
            start: at.start,
            end: at.end,
            text: String::new(),
        },
        HandleOp::InsertBefore => Span {
            start: at.start,
            end: at.start,
            text: line(&edit.text),
        },
        HandleOp::InsertAfter if whole_lines && at.end == file.text()?.len() => {
            snapshot.append(&edit.text)
        }
        HandleOp::InsertAfter => Span {
            start: at.end,
            end: at.end,
            text: line(&edit.text),
        },
    };
    Ok(adapted(&file, vec![span]))
}

/// A declaration's file and what its language server lists in it.
pub(super) struct Located {
    pub file: Change,
    pub outline: Outline,
}

/// Where `symbol` is declared. A module that `can_be_meant` as well is ambiguous with another item of
/// the name.
pub(super) async fn locate(
    servers: &Servers<'_>,
    root: &Path,
    symbol: &str,
    path: Option<&str>,
    can_be_meant: bool,
) -> Result<Located> {
    let hint = path
        .map(|path| paths::existing(root, path).map(|(_, absolute)| absolute))
        .transpose()?;
    let remote = crate::cluster::route_for_path(servers.remote, root, path).await?;
    let hint = hint.as_deref();
    let hit = match can_be_meant {
        true => resolve_symbol_or_module(remote, root, symbol, hint).await?,
        false => resolve_symbol(remote, root, symbol, hint).await?,
    };
    let absolute = std::fs::canonicalize(&hit.path).unwrap_or_else(|_| hit.path.clone());
    let rel = absolute
        .strip_prefix(root)
        .ok()
        .and_then(Path::to_str)
        .with_context(|| format!("{symbol} is declared outside the checkout"))?;
    let file = Change::existing(root, rel)?;
    let uri = prod_code_protocol::path::file_uri(&absolute);
    let answer = crate::tools::execute_lsp_query(
        remote,
        root,
        &absolute,
        "textDocument/documentSymbol",
        json!({"textDocument":{"uri":uri}}),
    )
    .await
    .with_context(|| format!("the outline of {rel}"))?;
    let outline = Outline::new(
        &Snapshot::new(rel, file.text()?),
        &answer,
        symbol,
        hit.line as usize,
        hit.col as usize,
    )?;
    Ok(Located { file, outline })
}

async fn by_symbol(servers: &Servers<'_>, root: &Path, edit: &SymbolEdit) -> Result<Placed> {
    // Only a function has a body to replace, and a module has neither fields nor methods.
    let of_an_item = [
        SymbolOp::ReplaceBody,
        SymbolOp::AddField,
        SymbolOp::AddMethod,
    ];
    let can_be_module = !of_an_item.contains(&edit.op);
    let path = edit.path.as_deref();
    let found = locate(servers, root, &edit.symbol, path, can_be_module).await?;
    let code = Code::new(&found.file.path, found.file.text()?)?;
    let spans = edit.spans(&code, &found.outline)?;
    Ok(adapted(&found.file, spans))
}
