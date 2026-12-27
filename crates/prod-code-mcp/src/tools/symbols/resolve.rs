/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::across_projects::symbol_search_across_projects;
use super::declared_at::names_item;
use super::matching::{
    ambiguous_candidates_error, bare_symbol_name, dedup_ties, no_symbol_message, qualifier_matches,
};
use super::sources::{
    find_identifier_on_line, identifier_at, identifier_starts_at, is_extension_declaration,
    is_use_declaration, remote_sources, source_text,
};
use super::stdlib_hits::find_stdlib_or_usage_hits;
use super::type_members::type_members;
use super::types::{MalformedLspCoordinate, SymbolHit};
use super::unindexed::{
    find_loaded_unindexed_declarations, find_unindexed_declarations, unindexed_declarations,
    unindexed_members,
};
use anyhow::{Context, Result};
use std::net::SocketAddr;
use std::path::Path;

#[cfg(test)]
#[path = "resolve_tests.rs"]
mod tests;

/// What a bare name means that a Rust module and another item have.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Modules {
    /// The other item. The module stays the answer when nothing else has the name.
    ComeLast,
    /// Either of them.
    Count,
}

/// Resolves a (possibly qualified) symbol name to its top-ranked tied candidates and whether
/// the query was explicitly qualified (`Type::name` / `pkg.Func`).
pub(crate) async fn resolve_symbol_ties(
    remote: SocketAddr,
    root: &Path,
    symbol: &str,
    hint: Option<&Path>,
    modules: Modules,
) -> Result<(bool, Vec<SymbolHit>)> {
    let absolute = super::relative::absolute_symbol(remote, root, symbol, hint).await?;
    // The labels of an overload (`update(value:options:)`) are not path segments.
    let (absolute, selector) = super::matching::split_selector(&absolute);
    // And neither are the generic arguments of a type (`JournalInner<ENTRY>::load_code`), for
    // the search, the owner lookup and the dependency scope alike (#2000).
    let absolute = super::matching::without_generics(absolute);
    // An owner spelled as rust-analyzer labels the block (`impl Element for TextElement::paint`,
    // which the closest-names list itself offers) is that block's type (#2053).
    let absolute = super::module_members::impl_owner_spelled_as_type(&absolute);
    let parts: Vec<&str> = absolute
        .split(['.', ':', '#', '/'])
        .map(|p| p.trim().trim_end_matches("()"))
        .filter(|p| !p.is_empty())
        .collect();
    let name = bare_symbol_name(parts.last().copied().unwrap_or(symbol));
    // TypeScript private names retain #, which otherwise separates qualifiers.
    let name = absolute
        .rsplit("::")
        .next()
        .filter(|part| part.starts_with('#') && !part[1..].contains(['.', ':', '#', '/']))
        .unwrap_or(name);
    let qualifier = parts.len().checked_sub(2).map(|i| parts[i]);
    // Every qualifying segment, for a path (`crate::module::item`) the hit's file spells out.
    let qualifiers = &parts[..parts.len().saturating_sub(1)];
    let exact: Vec<SymbolHit> = if qualifier.is_some() {
        // Fast-path: When looking up a qualified symbol (`Type::member`), resolve via the
        // owning type's outline first. The type itself (`qualifiers.last()`) is almost always
        // unique or has very few candidates, whereas common method names (`new`, `get`, `run`, `init`)
        // return 200+ unrelated candidates across the entire workspace and lead to expensive scans.
        // Malformed evidence aborts the lookup; any other failure falls back to the search.
        let members = match type_members(remote, root, qualifiers, name, hint).await {
            Ok(members) => members,
            Err(error) if error.downcast_ref::<MalformedLspCoordinate>().is_some() => {
                return Err(error);
            }
            Err(_) => Vec::new(),
        };
        if !members.is_empty() {
            members
        } else {
            let mut hits =
                symbol_search_across_projects(remote, root, &absolute, hint, 200).await?;
            if !hits.iter().any(|hit| {
                bare_symbol_name(&hit.name).eq_ignore_ascii_case(name)
                    && qualifier_matches(root, hit, qualifiers)
            }) {
                hits.extend(symbol_search_across_projects(remote, root, name, hint, 200).await?);
            }
            let (exact, mut others): (Vec<SymbolHit>, Vec<SymbolHit>) = hits
                .into_iter()
                .partition(|hit| bare_symbol_name(&hit.name).eq_ignore_ascii_case(name));
            others.extend(
                exact
                    .iter()
                    .filter(|hit| !qualifier_matches(root, hit, qualifiers))
                    .cloned(),
            );
            let (eligible, exact): (Vec<SymbolHit>, Vec<SymbolHit>) = exact
                .into_iter()
                .partition(|hit| qualifier_matches(root, hit, qualifiers));
            // A module is never a member of a type: `Exec::cancel` is not the `mod cancel;` of
            // a file that also has an `impl Exec` (#2045). A module is a qualified answer only
            // inside a module the qualifiers name; the rest stay suggestions, and the fallbacks
            // below still run.
            let mut eligible =
                super::module_members::modules_of_qualifiers(root, eligible, qualifiers, name);
            if eligible.is_empty() {
                // A path copied from a `use` line names the item where it is re-exported (#1582).
                eligible = exact
                    .into_iter()
                    .filter(|hit| super::reexport::reexported_as(root, hit, qualifiers, name))
                    .collect();
            }
            if !eligible.is_empty() {
                eligible
            } else {
                let stdlib_hits = find_stdlib_or_usage_hits(root, symbol, qualifiers, name, hint);
                if !stdlib_hits.is_empty() {
                    stdlib_hits
                } else {
                    // Read from source, these have no owner, so only the file's module path
                    // qualifies them: an item of the module, never a local or a parameter of
                    // one of its functions (#2020).
                    let of_module = |hit: &SymbolHit| {
                        qualifier_matches(root, hit, qualifiers)
                            && super::module_items::names_module_item(hit)
                    };
                    let mut unindexed_qualified: Vec<SymbolHit> =
                        find_unindexed_declarations(root, name, hint)
                            .await
                            .into_iter()
                            .filter(of_module)
                            .collect();
                    if unindexed_qualified.is_empty() {
                        unindexed_qualified =
                            find_loaded_unindexed_declarations(remote, root, name, hint)
                                .await
                                .into_iter()
                                .filter(of_module)
                                .collect();
                    }
                    if !unindexed_qualified.is_empty() {
                        unindexed_qualified
                    } else {
                        let dependencies = super::dependencies::dependency_symbol_search(
                            remote, root, &absolute, qualifiers, hint,
                        )
                        .await?;
                        let (found, nearby): (Vec<_>, Vec<_>) =
                            dependencies.into_iter().partition(|hit| {
                                bare_symbol_name(&hit.name).eq_ignore_ascii_case(name)
                            });
                        if !found.is_empty() {
                            found
                        } else {
                            if !nearby.is_empty() {
                                others = nearby;
                            } else if others.is_empty() {
                                let prefix: String = name.chars().take(3).collect();
                                others =
                                    symbol_search_across_projects(remote, root, &prefix, hint, 30)
                                        .await
                                        .unwrap_or_default();
                            }
                            anyhow::bail!("{}", no_symbol_message(symbol, name, &others));
                        }
                    }
                }
            }
        }
    } else {
        let hits = symbol_search_across_projects(remote, root, name, hint, 200).await?;
        let (exact, others): (Vec<SymbolHit>, Vec<SymbolHit>) = hits
            .into_iter()
            .partition(|hit| bare_symbol_name(&hit.name).eq_ignore_ascii_case(name));
        if exact.is_empty() {
            let unindexed_hits = find_unindexed_declarations(root, name, hint).await;
            if !unindexed_hits.is_empty() {
                unindexed_hits
            } else {
                let members = unindexed_members(remote, root, name, hint).await?;
                if !members.is_empty() {
                    members
                } else {
                    let loaded_hits =
                        find_loaded_unindexed_declarations(remote, root, name, hint).await;
                    if !loaded_hits.is_empty() {
                        loaded_hits
                    } else {
                        // An item of a dependency is answered where the checkout imports it,
                        // as the position form answers it (#2112).
                        let imported = super::imported::imported_name_hits(root, name, hint);
                        if !imported.is_empty() {
                            imported
                        } else {
                            let unindexed = unindexed_declarations(remote, root, name).await;
                            anyhow::bail!(
                                "{}{unindexed}",
                                no_symbol_message(symbol, name, &others)
                            );
                        }
                    }
                }
            }
        } else {
            exact
        }
    };
    // The overload the caller spelled out, when the declarations tell their labels apart. A
    // selector nothing declares leaves the candidates as they were.
    let exact = match selector {
        Some(selector) => {
            let chosen: Vec<SymbolHit> = exact
                .iter()
                .filter(|hit| super::matching::selector_matches(&hit.name, selector))
                .cloned()
                .collect();
            if chosen.is_empty() { exact } else { chosen }
        }
        None => exact,
    };
    let exact = super::current_position::at_current_positions(root, exact);
    let remote_texts = remote_sources(remote, &exact).await;
    // An explicit owner is not enough when the index or outline is stale. Qualified lookup
    // must point at the requested name in readable source, not merely rank that hit lower.
    let exact = if qualifier.is_some() {
        let mut verified: Vec<SymbolHit> = Vec::new();
        for mut hit in exact {
            let bare = bare_symbol_name(&hit.name);
            let raw_bare = bare.split(['(', '<']).next().unwrap_or(bare);
            let matches_exact =
                identifier_at(&hit.path, &remote_texts, hit.line, hit.col, &hit.name)
                    || identifier_at(&hit.path, &remote_texts, hit.line, hit.col, bare);
            if matches_exact {
                // A position already on the name stays. A stale one moves to the name's place on
                // the line, as an LSP column in UTF-16 code units (#1420).
                if let Some(text) = source_text(&hit.path, &remote_texts)
                    && let Some(row) = text.lines().nth(hit.line.saturating_sub(1) as usize)
                    && !identifier_starts_at(row, hit.col, raw_bare)
                    && let Some(col_idx) = find_identifier_on_line(row, raw_bare)
                {
                    hit.col = row[..col_idx].encode_utf16().count() as u32 + 1;
                }
                verified.push(hit);
            }
        }
        anyhow::ensure!(
            !verified.is_empty(),
            "no verified symbol named `{symbol}`: the index or outline positions do not match readable current source; refresh the project index or supply a current source position"
        );
        verified
    } else {
        exact
    };
    let hint_str = hint.map(|h| {
        let resolved = if h.is_absolute() {
            h.to_path_buf()
        } else {
            root.join(h)
        };
        resolved.to_string_lossy().into_owned()
    });
    let mut scored: Vec<(i32, SymbolHit)> = exact
        .into_iter()
        .map(|hit| {
            let bare = bare_symbol_name(&hit.name);
            let mut score = if bare == name { 100 } else { 60 };
            if qualifier.is_some() {
                score += super::search::owner_bonus(root, &hit, qualifiers);
            } else if hit.kind == "EnumMember" {
                // A bare name is the type's, not an enum's variant of the same name, which Rust
                // reaches as `Enum::Variant` (#325).
                score -= 20;
            } else if modules == Modules::ComeLast
                && hit.kind == "Module"
                && hit.path.extension().is_some_and(|ext| ext == "rs")
            {
                // And the function's, not that of `mod platform;` beside `fn platform`. A variant,
                // which has a path of its own, comes behind it all the same.
                score -= 15;
            }
            if let Some(h) = &hint_str {
                let p = hit.path.to_string_lossy();
                if *p == **h || p.starts_with(h.as_str()) {
                    score += 30;
                }
            }
            // The checkout's own symbol before a same-named one of the standard library or a
            // dependency, which gopls or rust-analyzer lists alongside (#345, #1079).
            if hit.path.starts_with(root)
                || crate::remote_fs::workspace_relative_path(root, &hit.path.to_string_lossy())
                    .is_some()
            {
                score += 5;
            }
            // An index can be stale or (clangd) point the right range at the wrong file:
            // the name must actually be at that position. A server that decorates the name
            // (`Type.name`) may point at the bare name, so either spelling counts.
            let text = source_text(&hit.path, &remote_texts);
            let mut rows = text.as_deref().unwrap_or("").lines();
            let row = rows.nth(hit.line.saturating_sub(1) as usize).unwrap_or("");
            if !identifier_starts_at(row, hit.col, bare) {
                score -= 1000;
            }
            // The sources have variables and fields of the name too, which an index leaves out.
            if hit.kind == "Declaration" && !names_item(row, hit.col.saturating_sub(1) as usize) {
                score -= 20;
            }
            (score, hit)
        })
        .collect();
    // A file given to disambiguate a bare name must hold a candidate: a re-export there counts,
    // and leads to its definition below. Only ranking by the file answered with a same-named
    // local of an unrelated test when the file had no such symbol (#2071). A qualified name
    // says where it is itself; its file is the one the path is read from (`self::fallback::cap`
    // from `src/pricing.rs`), and the full owner path wins over it.
    if qualifier.is_none()
        && let Some(hint) = hint.filter(|h| super::ambiguity::names_a_file(h))
        && !scored
            .iter()
            .any(|(_, hit)| super::ambiguity::in_hinted_file(root, hint, hit))
    {
        let hits: Vec<SymbolHit> = scored.iter().map(|(_, hit)| hit.clone()).collect();
        anyhow::bail!(
            "{}",
            super::ambiguity::not_in_hint_message(root, symbol, hint, &hits)
        );
    }
    // A re-export (`pub use sync::scan;`) is listed by the index next to the definition it
    // names. It is the same symbol, not a second candidate, and the answer is the definition.
    // It leaves before the best score is taken, so a path hint that only the re-export's file
    // matches cannot outrank the definition (#1402). It stays when no definition the source
    // confirms is left.
    let is_use: Vec<bool> = scored
        .iter()
        .map(|(_, h)| is_use_declaration(&h.path, &remote_texts, h.line))
        .collect();
    if scored
        .iter()
        .zip(&is_use)
        .any(|((score, _), is_use)| !is_use && *score > -500)
    {
        let mut is_use = is_use.into_iter();
        scored.retain(|_| !is_use.next().unwrap_or(false));
    }
    super::export_list::drop_export_specifiers(&mut scored, &remote_texts);
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.path.cmp(&b.1.path))
            .then_with(|| a.1.line.cmp(&b.1.line))
    });
    let Some(first) = scored.first() else {
        anyhow::bail!("no symbol named `{symbol}` matches criteria");
    };
    let best = first.0;
    let ties: Vec<&SymbolHit> = scored
        .iter()
        .filter(|(s, _)| *s == best)
        .map(|(_, h)| h)
        .collect();
    // So is a Swift `extension` of a type, listed under the type's name: the type's own
    // declaration is the answer (#358).
    let declarations: Vec<&SymbolHit> = ties
        .iter()
        .copied()
        .filter(|h| !is_extension_declaration(&h.path, &remote_texts, h.line))
        .collect();
    let ties = if declarations.is_empty() {
        ties
    } else {
        declarations
    };
    let deduped = dedup_ties(&ties);
    if deduped.is_empty() {
        anyhow::bail!("no candidate found for `{symbol}`");
    }
    Ok((qualifier.is_some(), deduped))
}

/// Resolves a (possibly qualified) symbol name to one position. A tie between different
/// locations is an error listing the candidates; no match is an error listing the closest names.
pub async fn resolve_symbol(
    remote: SocketAddr,
    root: &Path,
    symbol: &str,
    hint: Option<&Path>,
) -> Result<SymbolHit> {
    one_symbol(remote, root, symbol, hint, Modules::ComeLast).await
}

/// [`resolve_symbol`] for a tool that a module can be meant for as well. A name that it shares with
/// another item is ambiguous then.
pub(crate) async fn resolve_symbol_or_module(
    remote: SocketAddr,
    root: &Path,
    symbol: &str,
    hint: Option<&Path>,
) -> Result<SymbolHit> {
    one_symbol(remote, root, symbol, hint, Modules::Count).await
}

/// [`resolve_symbol_or_module`] for a move out of a file. In a script that takes what is at the top:
/// several declarations of one name there are one item, and a member is none.
pub(crate) async fn resolve_symbol_to_move(
    remote: SocketAddr,
    root: &Path,
    symbol: &str,
    hint: Option<&Path>,
) -> Result<SymbolHit> {
    let (_, found) = resolve_symbol_ties(remote, root, symbol, hint, Modules::Count).await?;
    match super::top_of_script::item(&found) {
        Some(hit) => Ok(hit),
        None if found.len() > 1 => Err(ambiguous_candidates_error(root, symbol, &found)),
        None => found.into_iter().next().context("no candidate"),
    }
}

async fn one_symbol(
    remote: SocketAddr,
    root: &Path,
    symbol: &str,
    hint: Option<&Path>,
    modules: Modules,
) -> Result<SymbolHit> {
    let (_, deduped) = resolve_symbol_ties(remote, root, symbol, hint, modules).await?;
    if deduped.len() > 1 {
        return Err(ambiguous_candidates_error(root, symbol, &deduped));
    }
    Ok(deduped.into_iter().next().unwrap())
}

/// Resolves a symbol name to one or more candidate positions for read-only navigation tools (#1120):
/// - When the query is an exact qualified name (`Type::name` or `pkg.Type.name`), always returns
///   all verified matches on that owner (e.g. overloads, or a struct field and method of the same name).
/// - When unqualified and `<= max_unqualified` candidates tie (default 3), returns all of them so
///   the caller can answer for every candidate in a single response.
/// - When unqualified and `> max_unqualified` candidates tie, returns the disambiguation error.
pub async fn resolve_symbol_candidates(
    remote: SocketAddr,
    root: &Path,
    symbol: &str,
    hint: Option<&Path>,
    max_unqualified: usize,
) -> Result<Vec<SymbolHit>> {
    let ties = resolve_symbol_ties(remote, root, symbol, hint, Modules::ComeLast);
    let (is_qualified, deduped) = super::search::while_reading(ties).await?;
    if deduped.len() <= 1 || is_qualified || deduped.len() <= max_unqualified {
        return Ok(deduped);
    }
    Err(ambiguous_candidates_error(root, symbol, &deduped))
}
