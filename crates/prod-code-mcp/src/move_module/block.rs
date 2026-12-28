/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The `mod b;` of a module, for the module that gets it.

use super::plan::{Plan, Transfer};
use crate::move_item::rust_syntax::{self as syntax, Declaration};
use crate::move_item::{conditions_beyond, elsewhere, outdented, with_conditions};
use anyhow::{Context, Result};
use ra_ap_syntax::{AstNode, Edition, ast};
use std::ops::Range;
use std::path::Path;

/// The lines of `text` that the declaration has for itself, with the comments and attributes above it, and
/// with a remark behind it.
pub(super) fn lines(text: &str, decl: &Declaration) -> Range<usize> {
    let line = syntax::line_start(text, decl.start);
    let is_first = text[line..decl.start].trim().is_empty();
    let start = if is_first { line } else { decl.start };
    start..syntax::line_end(text, syntax::behind_remark(text, decl.span.end))
}

/// The declaration in the `text` of the old parent as the new one gets it: it leads to the new file, and
/// is there for the same builds as before.
pub(super) fn of(
    plan: &Plan,
    transfer: &Transfer,
    (text, decl, name): (&str, &Declaration, &str),
) -> Result<String> {
    let edition = transfer.old.edition;
    anyhow::ensure!(
        text.get(decl.name_at..)
            .is_some_and(|it| it.starts_with(name)),
        "source declaration changed; nothing was written"
    );
    let view = syntax::unwrapped(text, edition);
    let (_, above) = view.with_call(text, lines(text, decl));
    let own = text[lines(text, decl)].replace("\r\n", "\n");
    let indent = own.len() - own.trim_start_matches([' ', '\t']).len();
    let mut own = outdented(&own, &own[..indent], edition);
    if !own.ends_with('\n') {
        own.push('\n');
    }
    own.insert_str(0, &above);
    let old = plan.graph.parent(&transfer.old)?;
    let modules = (
        old.module.segments.as_slice(),
        transfer.parent.module.segments.as_slice(),
    );
    // `pub(super) mod b;` is for another module there. All of the crate has what its root declares.
    if let Some(wider) = elsewhere(&own, modules, false, edition) {
        own = match modules.1.is_empty() {
            true => without_visibility(&wider, edition)?,
            false => wider,
        };
    }
    // Those of the `cfg_if!` that it stands in, and of its old parent.
    let around = view.conditions_at(decl.name_at);
    let above = Some(&transfer.around);
    let (mut conditions, unknown, dress) = conditions_beyond(&plan.graph, (&old, &around), above);
    if let Some(called) = unknown {
        anyhow::bail!(
            "`mod {name}` is only there for what `{called}` asks, and no `#[cfg]` can say that in \
             another module; nothing was written"
        );
    }
    let written = conditions_of(&own, edition);
    conditions.extend(dress);
    conditions.retain(|it| !written.contains(it));
    let own = with_conditions(&own, &conditions, edition);
    let new = &transfer.destination.file;
    let is_usual = syntax::files_of(&transfer.parent.module_dir, name).contains(new);
    retarget(
        &own,
        (transfer.parent.attribute_base(), new),
        edition,
        !is_usual,
    )
}

/// `pub`, or `pub(crate)`, of the declaration.
pub(super) fn visibility(block: &str, edition: Edition) -> Result<Option<String>> {
    Ok(syntax::visibility(module_in(block, edition)?.syntax()))
}

fn module_in(block: &str, edition: Edition) -> Result<ast::Module> {
    let tree = syntax::parse(block, edition);
    let mut all = tree.syntax().children().filter_map(ast::Module::cast);
    all.next().context("moved declaration is not a module")
}

fn without_visibility(block: &str, edition: Edition) -> Result<String> {
    let module = module_in(block, edition)?;
    let own = module.syntax().children().find_map(ast::Visibility::cast);
    let mut out = block.to_string();
    if let Some(own) = own {
        let span = syntax::range(own.syntax());
        let rest = &block[span.end..];
        out.replace_range(span.start..block.len(), rest.trim_start());
    }
    Ok(out)
}

fn conditions_of(block: &str, edition: Edition) -> Vec<String> {
    let attributes = module_in(block, edition).map(|it| {
        let all = it.syntax().children().filter_map(ast::Attr::cast);
        all.map(|it| it.syntax().text().to_string()).collect()
    });
    attributes.unwrap_or_default()
}

/// The blocks of two crates for one file: a library and a program can share their modules. The one with
/// the wider visibility counts.
pub(super) fn shared(
    known: Vec<String>,
    own: Vec<String>,
    edition: Edition,
) -> Result<Vec<String>> {
    const DIFFERENT: &str = "shared destination cannot preserve different per-root module \
                             attributes/docs; nothing was written";
    anyhow::ensure!(known.len() == own.len(), DIFFERENT);
    let both = known.into_iter().zip(own);
    let all = both.map(|(previous, block)| {
        let (old_prefix, old_visibility) = metadata(&previous, edition)?;
        let (prefix, visibility) = metadata(&block, edition)?;
        anyhow::ensure!(old_prefix == prefix, DIFFERENT);
        let mut combined = previous.clone();
        if old_visibility != visibility {
            anyhow::ensure!(
                old_visibility == "pub" || visibility == "pub",
                "shared destination has incompatible restricted visibility; nothing was written"
            );
            if visibility == "pub" {
                combined = block.clone();
            }
        }
        // Per-root path attributes can differ at the source, but resolve to the same
        // physical destination here. Retain a path attribute when any owner supplied it.
        if path_attribute(&combined, edition).is_none()
            && let Some(attr) =
                path_attribute(&previous, edition).or_else(|| path_attribute(&block, edition))
        {
            combined.insert_str(0, &format!("{attr}\n"));
        }
        Ok(combined)
    });
    all.collect()
}

/// What stands in front of the visibility, without a `#[path = ".."]`.
pub(super) fn prefix(block: &str, edition: Edition) -> Result<String> {
    let module = module_in(block, edition)?;
    let own = module.syntax().children();
    let visibility = own.filter_map(ast::Visibility::cast).next();
    let word = module
        .mod_token()
        .map(|it| usize::from(it.text_range().start()));
    let end = visibility
        .map(|it| syntax::range(it.syntax()).start)
        .or(word);
    let mut prefix = block[..end.unwrap_or(0)].to_string();
    let paths = module.syntax().children().filter_map(ast::Attr::cast);
    let paths = paths.filter(|it| it.simple_name().as_deref() == Some("path"));
    let paths: Vec<Range<usize>> = paths.map(|it| syntax::range(it.syntax())).collect();
    for own in paths.into_iter().rev() {
        // One behind the visibility is no part of it.
        if own.end > prefix.len() {
            continue;
        }
        let end = syntax::line_end(&prefix, own.end);
        prefix.replace_range(own.start..end, "");
    }
    Ok(prefix)
}

fn metadata(block: &str, edition: Edition) -> Result<(String, String)> {
    let module = module_in(block, edition)?;
    let visibility = module.syntax().children().find_map(ast::Visibility::cast);
    let mut ignored: Vec<_> = module
        .syntax()
        .children()
        .filter_map(ast::Attr::cast)
        .filter(|a| a.simple_name().as_deref() == Some("path"))
        .map(|a| syntax::range(a.syntax()))
        .collect();
    if let Some(vis) = &visibility {
        ignored.push(syntax::range(vis.syntax()));
    }
    let fingerprint: Vec<_> = module
        .syntax()
        .descendants_with_tokens()
        .filter_map(|n| n.into_token())
        .filter(|t| {
            !t.text().trim().is_empty()
                && !ignored.iter().any(|r| {
                    r.start <= usize::from(t.text_range().start())
                        && r.end >= usize::from(t.text_range().end())
                })
        })
        .map(|t| t.text().to_string())
        .collect();
    Ok((
        fingerprint.join("\0"),
        visibility.map_or_else(String::new, |v| v.syntax().text().to_string()),
    ))
}

fn path_attribute(block: &str, edition: Edition) -> Option<String> {
    let module = module_in(block, edition).ok()?;
    let mut own = module.syntax().children().filter_map(ast::Attr::cast);
    let path = own.find(|it| it.simple_name().as_deref() == Some("path"))?;
    Some(path.syntax().text().to_string())
}

/// The block with the new file in its `#[path = ".."]`. It gets one when `is_needed`.
pub(super) fn retarget(
    block: &str,
    (base, target): (&Path, &Path),
    edition: Edition,
    is_needed: bool,
) -> Result<String> {
    let mut out = block.to_string();
    let literal = crate::move_item::ownership::filesystem::path_literal(base, target)?;
    let module = module_in(block, edition)?;
    let own = module.syntax().children().filter_map(ast::Attr::cast);
    let mut spans: Vec<Range<usize>> = own.flat_map(syntax::active_path_literals).collect();
    let has_path = !spans.is_empty();
    spans.sort_by_key(|it| it.start);
    for span in spans.into_iter().rev() {
        out.replace_range(span, &literal);
    }
    if is_needed && !has_path {
        out.insert_str(0, &format!("#[path={literal}]\n"));
    }
    Ok(out)
}
