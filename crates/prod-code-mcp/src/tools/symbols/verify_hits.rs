/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Checks the positions of index and outline hits against the current source, so a stale index
//! never answers with the position (or body) of another declaration.

use super::declared_kinds::{can_be, scanned_as};
use super::matching::bare_symbol_name;
use super::name_sites::{Occurrence, Site, occurrences};
use super::sources::{
    RemoteSources, byte_at_utf16, find_identifier_on_line, identifier_at, identifier_starts_at,
    source_text,
};
use super::types::SymbolHit;
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// The name of `hit` as source spells it: no owner, parameter list or generic arguments.
fn raw_name(hit: &SymbolHit) -> &str {
    let bare = bare_symbol_name(&hit.name);
    bare.split(['(', '<']).next().unwrap_or(bare)
}

/// The hit when its name is at its line in readable source, with a stale column moved to the
/// name's place on the line (an LSP column in UTF-16 code units, #1420); `None` otherwise.
fn verified(hit: &SymbolHit, texts: &RemoteSources) -> Option<SymbolHit> {
    let bare = bare_symbol_name(&hit.name);
    let raw = raw_name(hit);
    if !(identifier_at(&hit.path, texts, hit.line, hit.col, &hit.name)
        || identifier_at(&hit.path, texts, hit.line, hit.col, bare))
    {
        return None;
    }
    let mut hit = hit.clone();
    if let Some(text) = source_text(&hit.path, texts)
        && let Some(row) = text.lines().nth(hit.line.saturating_sub(1) as usize)
        && !identifier_starts_at(row, hit.col, raw)
        && let Some(col_idx) = find_identifier_on_line(row, raw)
    {
        hit.col = row[..col_idx].encode_utf16().count() as u32 + 1;
    }
    Some(hit)
}

/// Keeps the hits of a qualified lookup whose name is in readable current source.
pub(super) fn verify_qualified(
    symbol: &str,
    hits: Vec<SymbolHit>,
    texts: &RemoteSources,
) -> Result<Vec<SymbolHit>> {
    let verified: Vec<SymbolHit> = hits.iter().filter_map(|hit| verified(hit, texts)).collect();
    anyhow::ensure!(
        !verified.is_empty(),
        "no verified symbol named `{symbol}`: the index or outline positions do not match readable current source; refresh the project index or supply a current source position"
    );
    Ok(verified)
}

/// A hit this resolution read from the source itself (the cold and unindexed paths), which no
/// index can have left behind.
fn read_from_source(hit: &SymbolHit) -> bool {
    matches!(hit.kind, "Declaration" | "Import")
}

/// A function or a type: a local binding of the same name is not what such a hit names.
fn names_item(hit: &SymbolHit) -> bool {
    matches!(
        hit.kind,
        "Function"
            | "Method"
            | "Constructor"
            | "Struct"
            | "Enum"
            | "Interface"
            | "Class"
            | "Module"
            | "Namespace"
    )
}

/// Whether the declaration at `place` can be the member `hit` names: false only when the index
/// gives a container and the source says the declaration belongs to another owner.
fn owned_by(hit: &SymbolHit, place: &Occurrence) -> bool {
    let last_segment = |container: &str| {
        container
            .split('<')
            .next()
            .and_then(|name| {
                name.split(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .next_back()
            })
            .unwrap_or_default()
            .to_string()
    };
    match (hit.container.as_deref(), place.owner.as_deref()) {
        (Some(container), Some(owner)) => last_segment(container) == owner,
        // A free function is no member of the owner the index gave, unless that owner is only
        // the file's own module.
        (Some(container), None) if place.free => {
            let name = last_segment(container);
            let stem = hit.path.file_stem().and_then(|s| s.to_str());
            name.is_empty()
                || Some(name.as_str()) == stem
                || matches!(name.as_str(), "crate" | "self" | "super")
        }
        _ => true,
    }
}

/// Where `hit` is in the current `text`, as a 1-based (line, UTF-16 column), given the places
/// `found` where the text declares, binds or imports its name. A hit whose line still declares
/// the name as the kind of thing the hit is stays there, at its own column when that is one of
/// the places and at the line's declaration otherwise. A hit whose line no longer does (the
/// name is gone from it, is only used or mentioned there, or is now declared there as
/// something else: a struct where the function was) moves to the file's one declaration of the
/// name that can be of its kind. `None` when the file has none or several: the hit is stale
/// and nothing says which declaration it meant. `scanned` is set for a hit the declaration
/// scan may have read from the source, which stays on a row that scan gives its kind.
fn current_position(
    hit: &SymbolHit,
    text: &str,
    found: &[Occurrence],
    scanned: bool,
) -> Option<(u32, u32)> {
    let column = |place: &Occurrence| {
        let row = text.lines().nth(place.line)?;
        Some(row.get(..place.at)?.encode_utf16().count() as u32 + 1)
    };
    let line = (hit.line as usize).wrapping_sub(1);
    let names_hit = |place: &&Occurrence| match place.site {
        Site::Declaration => {
            owned_by(hit, place)
                && (can_be(hit.kind, place.kinds)
                    || (scanned && scanned_as(hit.kind, text, &hit.path, place.line)))
        }
        Site::Binding => !names_item(hit),
        Site::Import | Site::Unjudged => true,
    };
    let mut on_line: Vec<&Occurrence> = found
        .iter()
        .filter(|place| place.line == line)
        .filter(names_hit)
        .collect();
    if !on_line.is_empty() {
        let pointed = text
            .lines()
            .nth(line)
            .and_then(|row| byte_at_utf16(row, hit.col.saturating_sub(1)));
        if on_line.iter().any(|place| Some(place.at) == pointed) {
            return Some((hit.line, hit.col));
        }
        on_line.sort_by_key(|place| place.site != Site::Declaration);
        return Some((hit.line, column(on_line[0])?));
    }
    let mut declared = found.iter().filter(|place| {
        place.site == Site::Declaration && can_be(hit.kind, place.kinds) && owned_by(hit, place)
    });
    match (declared.next(), declared.next()) {
        (Some(only), None) => Some((only.line as u32 + 1, column(only)?)),
        _ => None,
    }
}

/// Checks the hits of a bare-name lookup against the current source (#2147). A hit that cannot
/// be read here, and one this resolution read from the source itself, stay as they are. A hit
/// from an index stays where the source still declares its name, with a stale column corrected;
/// otherwise it moves to the file's only current declaration of the name, or is dropped. When
/// none is left the index is reported as behind the source.
pub(super) fn verify_unqualified(
    symbol: &str,
    hits: Vec<SymbolHit>,
    texts: &RemoteSources,
) -> Result<Vec<SymbolHit>> {
    if hits.is_empty() {
        return Ok(hits);
    }
    let mut kept: Vec<SymbolHit> = Vec::new();
    let mut read: HashMap<(PathBuf, String), Vec<Occurrence>> = HashMap::new();
    for hit in hits {
        if read_from_source(&hit) {
            kept.push(hit);
            continue;
        }
        let Some(text) = source_text(&hit.path, texts) else {
            kept.push(hit);
            continue;
        };
        let raw = raw_name(&hit).to_string();
        let found = read
            .entry((hit.path.clone(), raw))
            .or_insert_with_key(|(path, raw)| occurrences(&text, path, raw));
        // The declaration scan reads a dependency kept on the build node and a Swift file the
        // index has not reached; an index names every other hit that gets here.
        let scanned = !hit.path.is_file() || hit.path.extension().is_some_and(|e| e == "swift");
        let Some((line, col)) = current_position(&hit, &text, found, scanned) else {
            continue;
        };
        kept.push(SymbolHit { line, col, ..hit });
    }
    // A hit that moved may land on a declaration another hit already names: one candidate per
    // resolved declaration, whatever the order of the hits.
    let mut seen = HashSet::new();
    kept.retain(|k| seen.insert((k.path.clone(), k.line, k.col, k.kind)));
    anyhow::ensure!(
        !kept.is_empty(),
        "no verified symbol named `{symbol}`: the symbol index is behind the source (the indexed position no longer holds the declaration of `{symbol}` the index lists, and the file has no single current declaration of it to move to); wait for the project index to catch up, refresh it, or supply a current source position"
    );
    Ok(kept)
}

#[cfg(test)]
#[path = "verify_hits_tests.rs"]
mod tests;
