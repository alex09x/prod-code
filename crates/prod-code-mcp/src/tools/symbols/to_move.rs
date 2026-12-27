/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::matching::ambiguous_candidates_error;
use super::resolve::{Modules, resolve_symbol_ties};
use super::types::SymbolHit;
use anyhow::{Context, Result};
use std::net::SocketAddr;
use std::path::Path;

/// [`super::resolve_symbol_or_module`] for a move out of a file. It takes what is at the top: a
/// member is no item, and several declarations of one name in a script are one.
pub(crate) async fn resolve_symbol_to_move(
    remote: SocketAddr,
    root: &Path,
    symbol: &str,
    hint: Option<&Path>,
) -> Result<SymbolHit> {
    let plain = symbol.replace("r#", "");
    let file = hint.map(|it| root.join(it));
    let file = file.filter(|it| it.extension().is_some_and(|it| it == "rs"));
    if let Some(hit) = file.and_then(|it| super::rust_items::named(&it, &plain)) {
        return Ok(hit);
    }
    let (_, found) = resolve_symbol_ties(remote, root, &plain, hint, Modules::Count).await?;
    let one = super::top_of_script::item(&found).or_else(|| super::rust_items::item(&found));
    let is_one_file = found.iter().all(|it| it.path == found[0].path);
    match one {
        Some(hit) => Ok(hit),
        None if found.len() > 1 && is_one_file => {
            let error = ambiguous_candidates_error(root, symbol, &found);
            Err(anyhow::anyhow!(
                "{error}\nThey are in one file: name one of them by its `path` with `line` and \
                 `character` (`--path FILE --line N`)"
            ))
        }
        None if found.len() > 1 => Err(ambiguous_candidates_error(root, symbol, &found)),
        None => found.into_iter().next().context("no candidate"),
    }
}
