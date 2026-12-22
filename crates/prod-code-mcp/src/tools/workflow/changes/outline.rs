/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The declarations of one file as its language server lists them, placed in the file's text.

use super::spans::Snapshot;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::ops::Range;

#[derive(Clone, Debug)]
pub(super) struct Symbol {
    pub name: String,
    pub kind: u64,
    pub range: Range<usize>,
    pub name_at: usize,
    parent: Option<usize>,
}

impl Symbol {
    pub const ENUM: u64 = 10;

    /// Properties, fields, variables, constants and enum members.
    pub fn is_field(&self) -> bool {
        matches!(self.kind, 7 | 8 | 13 | 14 | 22)
    }

    pub fn is_impl(&self) -> bool {
        self.name == "impl" || self.name.starts_with("impl ") || self.name.starts_with("impl<")
    }
}

#[derive(Debug)]
pub(super) struct Outline {
    pub symbols: Vec<Symbol>,
    /// The declaration the edit names.
    pub target: usize,
}

impl Outline {
    /// `answer` is a `textDocument/documentSymbol` result for `source`; `line` and `character`
    /// (1-based) are where the name of the wanted declaration is.
    pub fn new(
        snapshot: &Snapshot,
        answer: &Value,
        symbol: &str,
        line: usize,
        character: usize,
    ) -> Result<Self> {
        let mut symbols = Vec::new();
        collect(snapshot, answer, None, &mut symbols)?;
        let at = snapshot.position(line.saturating_sub(1), character.saturating_sub(1));
        // The innermost: a server may list a class and its constructor at one place.
        let target =
            symbols
                .iter()
                .enumerate()
                .filter(|(_, found)| {
                    found.name_at <= at && at < found.name_at + found.name.len().max(1)
                })
                .chain(symbols.iter().enumerate().filter(|(_, found)| {
                    found.range.contains(&at) && last_name(symbol) == found.name
                }))
                .min_by_key(|(_, found)| found.range.len())
                .map(|(index, _)| index);
        let Some(target) = target else {
            bail!("the language server lists no declaration of {symbol} at line {line}");
        };
        Ok(Self { symbols, target })
    }

    pub fn target(&self) -> &Symbol {
        &self.symbols[self.target]
    }

    pub fn children(&self, of: usize) -> impl DoubleEndedIterator<Item = &Symbol> {
        self.symbols
            .iter()
            .filter(move |symbol| symbol.parent == Some(of))
    }
}

fn last_name(symbol: &str) -> &str {
    symbol.rsplit([':', '.', '/', '#']).next().unwrap_or(symbol)
}

fn offset(snapshot: &Snapshot, position: &Value) -> Result<usize> {
    let number = |key: &str| {
        position[key]
            .as_u64()
            .and_then(|number| usize::try_from(number).ok())
            .context("a symbol of the outline has a malformed range")
    };
    Ok(snapshot.position(number("line")?, number("character")?))
}

fn collect(
    snapshot: &Snapshot,
    answer: &Value,
    parent: Option<usize>,
    out: &mut Vec<Symbol>,
) -> Result<()> {
    for item in answer.as_array().into_iter().flatten() {
        let range = item
            .get("range")
            .or_else(|| item.pointer("/location/range"))
            .context("a symbol of the outline has no range")?;
        let name = item["name"].as_str().unwrap_or_default().to_string();
        let start = offset(snapshot, &range["start"])?;
        // `mod name;` comes with an end before its start.
        let end = offset(snapshot, &range["end"])?.max(start);
        let name_at = match item.get("selectionRange") {
            Some(selection) => offset(snapshot, &selection["start"])?,
            None => start,
        };
        out.push(Symbol {
            kind: item["kind"].as_u64().unwrap_or_default(),
            range: start..end,
            name_at,
            name,
            parent,
        });
        let index = out.len() - 1;
        if let Some(children) = item.get("children") {
            collect(snapshot, children, Some(index), out)?;
        }
    }
    Ok(())
}
