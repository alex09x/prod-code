/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `read`: a piece of a file, or a declaration with its comments, and a handle to it.

use super::code::Code;
use super::decl::Decl;
use super::handle::Handle;
use super::placed::{Servers, locate};
use super::request::LineRange;
use super::spans::Snapshot;
use super::{Change, paths};
use anyhow::{Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

const MAX_READ_BYTES: usize = 64 * 1024;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    range: Option<LineRange>,
    #[serde(default)]
    symbol: Option<String>,
}

pub(in super::super) async fn read(
    servers: &Servers<'_>,
    root: &Path,
    args: Value,
) -> Result<Value> {
    let args: ReadArgs = serde_json::from_value(args)?;
    let root = paths::resolve_root(root)?;
    let (file, range) = match (&args.symbol, &args.path) {
        (Some(symbol), path) => {
            ensure!(args.range.is_none(), "read takes a symbol or a range");
            let found = locate(servers, &root, symbol, path.as_deref(), false).await?;
            let range = declaration(&found.file, &found.outline)?;
            (found.file, range)
        }
        (None, Some(path)) => {
            let file = Change::existing(&root, path)?;
            let lines = file.text()?.lines().count();
            ensure!(lines > 0, "{path} is empty");
            let range = args.range.unwrap_or(LineRange {
                start_line: 1,
                end_line: lines,
                start_character: None,
                end_character: None,
            });
            (file, range)
        }
        (None, None) => bail!("read needs a path or a symbol"),
    };
    let text = file.text()?;
    let at = Snapshot::new(&file.path, text).lines(range)?;
    ensure!(
        at.len() <= MAX_READ_BYTES,
        "lines {}-{} of {} are {} bytes; read at most {MAX_READ_BYTES} at once",
        range.start_line,
        range.end_line,
        file.path,
        at.len()
    );
    let handle = Handle::new(
        &root,
        &file.path,
        file.base.as_deref().unwrap_or_default(),
        range,
    );
    Ok(json!({
        "path": file.path,
        "start_line": range.start_line,
        "end_line": range.end_line,
        "total_lines": text.lines().count(),
        "text": &text[at],
        "handle": handle.to_string(),
    }))
}

/// The lines of the declaration, or its exact range when it shares them.
fn declaration(file: &Change, outline: &super::outline::Outline) -> Result<LineRange> {
    let text = file.text()?;
    let symbol = outline.target();
    let snapshot = Snapshot::new(&file.path, text);
    let (start, end, own_lines) = match Code::new(&file.path, text) {
        Ok(code) => {
            let decl = Decl::locate(&code, symbol.range.clone(), symbol.name_at);
            (decl.outer, decl.end, decl.own_lines)
        }
        Err(_) => (symbol.range.start, symbol.range.end, true),
    };
    let ((start_line, start), (end_line, end)) = (snapshot.place_of(start), snapshot.place_of(end));
    Ok(LineRange {
        start_line,
        end_line,
        start_character: (!own_lines).then_some(start),
        end_character: (!own_lines).then_some(end),
    })
}
