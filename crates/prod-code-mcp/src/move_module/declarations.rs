/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The declaration of the module leaves its old parent and arrives in the new one.

use super::block;
use super::parent::NewParent;
use super::plan::{Plan, Transfer};
use crate::move_item::{
    arriving_imports, declare_in_braces, declare_lines_in, declare_module_in, new_visibility,
    notice, rust_syntax as syntax, without_import,
};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::PathBuf;

type Texts = BTreeMap<PathBuf, String>;

/// What goes out of a file, by its place in there.
enum Gone {
    /// The declaration, down to this place.
    Lines(usize),
    /// A part of an import of the module.
    Import,
}

/// Writes both parents in `texts`.
pub(super) fn transfer(plan: &Plan, texts: &mut Texts, name: &str) -> Result<()> {
    let mut gone: BTreeMap<PathBuf, BTreeMap<usize, Gone>> = BTreeMap::new();
    let mut blocks: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
    for transfer in &plan.transfers {
        let old = plan.graph.parent(&transfer.old)?;
        let text = syntax::read(&old.file)?;
        let mut own = Vec::new();
        for decl in &transfer.declared {
            own.push(block::of(plan, transfer, (&text, decl, name))?);
            let lines = block::lines(&text, decl);
            let view = syntax::unwrapped(&text, transfer.old.edition);
            let (lines, _) = view.with_call(&text, lines);
            let known = gone.entry(old.file.clone()).or_default();
            known.insert(lines.start, Gone::Lines(lines.end));
        }
        let both = (&transfer.old, &transfer.parent);
        let imports = arriving_imports(&plan.graph, both)?.into_iter();
        let known = gone.entry(transfer.parent.file.clone()).or_default();
        known.extend(imports.map(|at| (at, Gone::Import)));
        // One file that several crates have gets a single declaration.
        let file = transfer.parent.file.clone();
        let own = match blocks.remove(&file) {
            Some(known) => block::shared(known, own, transfer.parent.edition)?,
            None => own,
        };
        blocks.insert(file, own);
        texts.entry(old.file).or_insert(text);
    }
    let first = plan.transfers.first();
    let first = first.context("the module has no crate")?;
    let edition = first.old.edition;
    // A new parent stands under the notice of the old one, and has its line ends.
    let old = syntax::read(&plan.graph.parent(&first.old)?.file)?;
    if let Some(made) = &plan.made {
        texts.insert(made.file.clone(), notice(&old).unwrap_or_default());
    }
    for (file, all) in gone {
        let mut text = match texts.remove(&file) {
            Some(text) => text,
            None => syntax::read(&file)?,
        };
        // Each one moves what is behind it.
        for (at, what) in all.into_iter().rev() {
            match what {
                Gone::Lines(end) => take_out(&mut text, at..end),
                Gone::Import => text = without_import(&text, at, edition),
            }
        }
        texts.insert(file, text);
    }
    let mut done = BTreeSet::new();
    for transfer in &plan.transfers {
        let parent = &transfer.parent;
        if !done.insert(parent.file.clone()) {
            continue;
        }
        let text = match texts.remove(&parent.file) {
            Some(text) => text,
            None => syntax::read(&parent.file)?,
        };
        let text = with_blocks(plan, transfer, (text, name), &blocks[&parent.file])?;
        texts.insert(parent.file.clone(), text);
    }
    if let Some(made) = &plan.made {
        if let Some(text) = texts.get_mut(&made.file).filter(|_| old.contains("\r\n")) {
            *text = text.replace("\r\n", "\n").replace('\n', "\r\n");
        }
        let block = blocks.get(&made.file).and_then(|it| it.first());
        let own = block::visibility(block.map_or("", String::as_str), edition)?;
        declare(plan, texts, (made, own.as_deref()))?;
    }
    Ok(())
}

/// Declares the new parent in the modules above it. A path to what is `own` of the old one, and open to
/// others there, has to go through it.
fn declare(plan: &Plan, texts: &mut Texts, (made, own): (&NewParent, Option<&str>)) -> Result<()> {
    let mut done = BTreeSet::new();
    for (it, above) in &made.modules {
        if !done.insert((above.file.clone(), above.scope.start)) {
            continue;
        }
        let old = plan
            .transfers
            .iter()
            .find(|one| one.old.identity == it.identity);
        let old = plan
            .graph
            .parent(&old.context("the module has no crate")?.old)?;
        let visibility = new_visibility(&plan.graph, (&old, it), (own, false));
        let visibility = visibility.map_or(String::new(), |it| format!("{it} "));
        let name = it.module.segments.last().map_or("", String::as_str);
        let text = match texts.remove(&above.file) {
            Some(text) => text,
            None => syntax::read(&above.file)?,
        };
        let text = match above.scope.start {
            0 => declare_module_in(&text, name, &visibility, above.edition),
            _ => {
                let scope = plan.graph.scope_in(above, &text)?;
                declare_in_braces(&text, scope, &format!("{visibility}mod {name};\n"))
            }
        };
        texts.insert(above.file.clone(), text);
    }
    Ok(())
}

/// Removes these lines. One blank line of the two around them is enough, and none at the start or at the
/// end.
fn take_out(text: &mut String, span: Range<usize>) {
    let is_blank = |it: Option<&str>| it.is_none_or(|it| it.trim().is_empty());
    let above = syntax::without_mark(&text[..span.start])
        .lines()
        .next_back();
    // `mod a {`
    let is_first = above.is_some_and(|it| it.trim_end().ends_with('{'));
    let below = text[span.end..].split_inclusive('\n').next();
    let is_double = (is_blank(above) || is_first) && is_blank(below);
    let more = below.filter(|_| is_double).map_or(0, str::len);
    let is_blank_above = is_blank(above);
    text.replace_range(span.start..span.end + more, "");
    if is_blank_above && text[span.start..].trim().is_empty() {
        let kept = text[..span.start].trim_end().len();
        let end = text[kept..].find('\n').filter(|_| kept > 0);
        text.truncate(kept + end.map_or(0, |it| it + 1));
    }
}

/// The `text` of the new parent with the declaration.
fn with_blocks(
    plan: &Plan,
    transfer: &Transfer,
    (text, name): (String, &str),
    blocks: &[String],
) -> Result<String> {
    let parent = &transfer.parent;
    let edition = parent.edition;
    let scope = match &plan.made {
        Some(_) => 0..text.len(),
        None => plan.graph.scope_in(parent, &text)?,
    };
    let known = syntax::all_declarations(&text, scope.clone(), edition);
    let known = known.into_iter().find(|it| it.name == name);
    if let Some(known) = known {
        return filled(plan, transfer, (text, &known), blocks);
    }
    let block = blocks.concat();
    Ok(match parent.scope.start {
        0 => declare_lines_in(&text, &block, edition),
        _ => declare_in_braces(&text, scope, &block),
    })
}

/// The same where a declaration waits for the file already. That one stays as it is, and gets what
/// stands in front of the one that arrives.
fn filled(
    plan: &Plan,
    transfer: &Transfer,
    (mut text, known): (String, &syntax::Declaration),
    blocks: &[String],
) -> Result<String> {
    let (parent, new) = (&transfer.parent, &transfer.destination);
    let is_this = new.declaration.as_ref();
    let is_this = is_this.is_some_and(|(_, it)| it.name == known.name);
    anyhow::ensure!(
        is_this && blocks.len() == 1,
        "destination already declares another module with this name; nothing was written"
    );
    let prefix = block::prefix(&blocks[0], parent.edition)?;
    let is_path_needed = plan.transfers.iter().any(|it| {
        let usual = syntax::files_of(&it.parent.module_dir, &known.name);
        it.parent.file == parent.file && !usual.contains(&it.destination.file)
    });
    let own = &text[known.span.clone()];
    let base = parent.attribute_base();
    let own = block::retarget(own, (base, &new.file), parent.edition, is_path_needed)?;
    let whole = format!("{prefix}{own}");
    let whole = match text.contains("\r\n") {
        true => whole.replace("\r\n", "\n").replace('\n', "\r\n"),
        false => whole,
    };
    text.replace_range(known.span.clone(), &whole);
    Ok(text)
}
