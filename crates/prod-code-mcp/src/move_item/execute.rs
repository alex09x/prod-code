/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use anyhow::{Context, Result};
use ra_ap_syntax::AstNode;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use super::budget::{MoveBudget, document_symbols};
use super::child::{move_to_child, requires_parent_scope};
use super::globs::{Kept, Moved};
use super::import_bound::{imports_name, super_import_reaches};
use super::imports::{
    add_import, carry_imports, defines, drop_import, drop_private_import, has_use_super_glob,
    use_statements,
};
use super::item::{append_item, cut, display, move_inherent_method, offset_of, span_at};
use super::module::extract_inline_module;
use super::types::Move;
use super::uses::{Position, requalify, uses_of_its_own};
use super::{plan::ItemPlan, rust_syntax};

/// Moves the declaration at `file:line:col` into `target`, rewriting the imports of every file
/// that uses it. Nothing is written unless `apply`, and not then if it does not compile.
#[allow(clippy::too_many_arguments)]
pub async fn move_item(
    remote: SocketAddr,
    root: &Path,
    file: &Path,
    line: u32,
    col: u32,
    target: &Path,
    apply: bool,
    force: bool,
) -> Result<Move> {
    anyhow::ensure!(
        file != target,
        "the item is already in {}",
        display(root, target)
    );
    let ext = file.extension().and_then(|s| s.to_str()).unwrap_or("");
    if ext != "rs" {
        return crate::move_polyglot::move_item(
            remote, root, file, line, col, target, apply, force,
        )
        .await;
    }
    let budget = MoveBudget::new();
    let source_text = ItemPlan::source(root, file, target)?;
    let plan = ItemPlan::new(root, file, target, line, col, &source_text)?;
    let (graph, from_owners, to_owners) = (&plan.graph, &plan.from, &plan.to);
    let from_module = from_owners[0].module.clone();
    let mut to_module = to_owners[0].module.clone();
    let mut new_module_parent = plan.new_module_parent.clone();
    let mut target_text = plan.target_text.clone();
    anyhow::ensure!(
        from_module != to_module,
        "{} and {} are the same module",
        display(root, file),
        display(root, target)
    );

    let symbols = budget
        .run(
            "reading document symbols",
            document_symbols(remote, root, file),
        )
        .await?;
    let child = from_module.krate == to_module.krate
        && to_module.segments.len() == from_module.segments.len() + 1
        && to_module.segments.starts_with(&from_module.segments);
    let edition = rust_syntax::edition(&from_owners[0].root);
    let analyzer_span = span_at(&symbols, line);
    // The outline is the analyzer's view of the file; the text is read from disk just now. When
    // the two disagree (an earlier move left the analyzer's positions behind) the syntax wins.
    let (name, decl_start, decl_end) = match analyzer_span {
        Some((name, start, end))
            if rust_syntax::item_at(&source_text, start, edition).is_some_and(|node| {
                node.children()
                    .find_map(ra_ap_syntax::ast::Name::cast)
                    .is_some_and(|n| n.text() == name)
            }) =>
        {
            (name, start, end)
        }
        _ => rust_syntax::declaration_span_at(&source_text, line, col, edition)
            .with_context(|| format!("no declaration at line {line}"))?,
    };
    // A method needs a verified inherent impl of the same owner (#196, #1084).
    let decl_offset = crate::signature::offset_of(&source_text, decl_start, 1).unwrap_or(0);
    let enclosing_impl = crate::extract_field::impl_blocks(&source_text)
        .into_iter()
        .find(|(_, _, open, close)| *open < decl_offset && decl_offset < *close);
    let mut target_impl_idx = None;
    let mut target_owner_binding = None;
    if let Some((ref owner, impl_at, impl_open, _)) = enclosing_impl {
        let is_inherent = !source_text[impl_at..impl_open].contains(" for ");
        if is_inherent && from_module.krate == to_module.krate {
            let plan = super::target_impl::prepare_target_impl(
                &budget,
                remote,
                root,
                file,
                &source_text,
                (impl_at, impl_open),
                target,
                &target_text,
                owner,
                new_module_parent.is_some(),
                &graph,
                &to_owners,
                edition,
            )
            .await?;
            target_text = plan.text;
            target_impl_idx = Some(plan.index);
            target_owner_binding = Some(plan.owner_binding);
        }
        if target_impl_idx.is_none() {
            anyhow::bail!(
                "`{name}` belongs to `impl {owner}`; move it to another type with \
                 `code_move_method` (`prod-code move-method <file> <line> <col>` with `--to-param \
                 <name>` for a method, `--to-type <Type>` for an associated function)"
            );
        }
    }
    // A `mod x;` line declares a module whose code is in its own file; cutting the line would
    // move nothing of it (#188).
    let module_declaration = format!("mod {name};");
    if source_text
        .lines()
        .skip(decl_start.saturating_sub(1) as usize)
        .take((decl_end + 1).saturating_sub(decl_start) as usize)
        .any(|l| l.trim_end().ends_with(&module_declaration))
    {
        anyhow::bail!(
            "`{name}` is a module with its own file; move the module with `code_move_module` \
             (`prod-code move-module <its file> --to <new file>`)"
        );
    }
    rust_syntax::ensure_whole_lines(&source_text, decl_start, &name, edition)?;
    let start = rust_syntax::item_start(&source_text, decl_start, edition);
    let mut created = None;
    let inline_extraction = if enclosing_impl.is_none() && target_text.trim().is_empty() {
        extract_inline_module(&source_text, start, decl_end, &name, file, target)
    } else {
        None
    };
    let extracted_inline_mod = inline_extraction.is_some();
    // Ask before the text moves: afterwards the declaration is not where the analyzer left it.
    let refs = if extracted_inline_mod {
        Vec::new()
    } else {
        budget
            .run(
                "finding references",
                crate::signature::references(remote, root, file, line, col),
            )
            .await
            .with_context(|| format!("cannot find the uses of `{name}`; nothing was planned"))?
    };
    if enclosing_impl.is_none() {
        let there = refs.iter().filter(|(path, ..)| path == target);
        let there: Vec<(u32, u32)> = there.map(|(_, line, col)| (*line, *col)).collect();
        if !there.is_empty() {
            let module = graph.caller_spelling(to_owners, to_owners)?;
            target_text = uses_of_its_own(&target_text, &there, &name, &module);
        }
    }
    let (source_new, mut target_new, item, mut carried) =
        if let Some((_, impl_at, impl_open, impl_close)) = enclosing_impl {
            move_inherent_method(
                &source_text,
                &target_text,
                target_impl_idx,
                (impl_at, impl_open, impl_close),
                start,
                decl_start,
                decl_end,
            )
        } else if let Some((source_new, target_new)) = inline_extraction {
            new_module_parent = None;
            let mut segs = from_module.segments.clone();
            segs.push(name.clone());
            to_module.segments = segs;
            created = Some((display(root, target), display(root, file)));
            let (_, raw_item) = cut(&source_text, start, decl_end);
            (source_new, target_new, raw_item, Vec::new())
        } else {
            let (source_new, item) = cut(&source_text, start, decl_end);
            let (target_with_imports, item, mut carried) = if child {
                let inherit_parent = requires_parent_scope(
                    &source_new,
                    &item,
                    &symbols,
                    (decl_start, decl_end),
                    from_owners[0].test_crate,
                    to_module.segments.last().map_or("", String::as_str),
                );
                let (target_with_imports, item, carried) =
                    move_to_child(&source_text, &item, &target_text, inherit_parent, edition)?;
                let item = super::child_fields::widen_accessed_fields(
                    &budget,
                    remote,
                    root,
                    file,
                    &source_text,
                    (start, decl_start, decl_end),
                    &name,
                    target,
                    &plan,
                    &refs,
                    &item,
                    edition,
                )
                .await?;
                (target_with_imports, item, carried)
            } else if to_owners.iter().any(|owner| {
                owner
                    .declaration
                    .as_ref()
                    .is_some_and(|(parent, _)| parent == file)
            }) && has_use_super_glob(&target_text)
            {
                (target_text.clone(), item, Vec::new())
            } else {
                let (text, carried) = carry_imports(&source_text, &item, &target_text);
                (text, item, carried)
            };
            let has_external_reference = refs.iter().any(|(path, reference_line, _)| {
                path != file || *reference_line < start || *reference_line > decl_end
            });
            let item = if has_external_reference {
                let widened = super::visibility::widen_private_function(&item, &name, edition)?;
                if widened != item {
                    carried.push(format!(
                        "`{name}` is now `pub(crate)`: other modules still use it"
                    ));
                }
                widened
            } else {
                item
            };
            let target_new = if target_with_imports.trim().is_empty() {
                let ending = source_text
                    .split_inclusive('\n')
                    .nth(decl_end.saturating_sub(1) as usize)
                    .filter(|line| line.ends_with("\r\n"))
                    .map_or("\n", |_| "\r\n");
                format!("{item}{ending}")
            } else {
                append_item(&target_with_imports, &item)
            };
            (source_new, target_new, item, carried)
        };
    if let Some(binding) = target_owner_binding {
        let (text, note) =
            super::target_impl::ensure_owner_binding(&target_new, &item, &binding, edition)?;
        target_new = text;
        if let Some(note) = note {
            carried.push(note);
        }
    }

    // What a file calls by another name goes by the line that gives it, and that one is among the
    // rest. The file is checked with the others.
    let (refs, by_other_name) = crate::signature::split_other_names(refs, &name)?;

    let mut rewritten: BTreeMap<PathBuf, String> = BTreeMap::new();
    rewritten.insert(file.to_path_buf(), source_new);
    rewritten.insert(target.to_path_buf(), target_new);
    // The analyzer reported these against the file as it is now. In the file the item just
    // left, everything below the hole has moved up by as many lines as the item was long, and
    // a position that is not adjusted points at the wrong text.
    let removed = decl_end - start + 1;
    let mut by_file: BTreeMap<PathBuf, Vec<(u32, u32)>> = BTreeMap::new();
    for (path, l, c) in refs {
        let l = if path == file {
            // A reference inside the item travelled with it.
            if l >= start && l <= decl_end {
                continue;
            }
            if l > decl_end { l - removed } else { l }
        } else {
            l
        };
        by_file.entry(path).or_default().push((l, c));
    }

    let mut imports: Vec<String> = carried
        .into_iter()
        .map(|note| format!("{}: {note}", display(root, target)))
        .collect();
    // A private function or type moved to a sibling module stays private there, while another
    // module still names it; `pub(crate)` is the narrowest visibility that reaches a sibling
    // (#1933). A move into a child keeps its own rules, and a method its `impl`'s.
    if enclosing_impl.is_none()
        && !extracted_inline_mod
        && !child
        && by_file.keys().any(|path| path != target)
        && let Some(widened) = super::visibility::with_crate_visibility(&item, edition)
        && let Some(text) = rewritten.get_mut(target)
        && text.contains(&item)
    {
        *text = text.replacen(&item, &widened, 1);
        imports.push(format!(
            "{}: `{name}` is now `pub(crate)`: other modules still use it",
            display(root, target)
        ));
    }
    let ends = (from_owners.as_slice(), to_owners.as_slice());
    let shown = Moved::new(graph, ends, &name, (&source_text, decl_start));
    let shown = shown.filter(|_| enclosing_impl.is_none() && !extracted_inline_mod);
    let shown_in = shown.as_ref().map(|it| it.sources(&BTreeMap::new()));
    let mut by_old = false;
    let left_alone = Vec::new();
    let mut unmatched = Vec::new();
    let mut callers: Vec<PathBuf> = Vec::new();
    if enclosing_impl.is_some() {
        for path in by_file.keys() {
            if !rewritten.contains_key(path) {
                callers.push(path.clone());
            }
        }
    } else {
        for (path, positions) in &by_file {
            if path == target {
                // The declaration now lives here, but an import of its old path (notably a
                // parent's re-export from the child) still points at the file it left (#1201).
                let (text, dropped) = drop_import(&rewritten[target], &name);
                for note in dropped {
                    imports.push(format!("{}: {note}", display(root, path)));
                }
                rewritten.insert(target.to_path_buf(), text);
                continue;
            }
            let callers = graph.owners(path, None)?;
            let prefix = graph.caller_spelling(&callers, to_owners)?;
            // Taken as empty, the file would be written back as only its new imports (#446).
            let current = match rewritten.get(path) {
                Some(text) => text.clone(),
                None => std::fs::read_to_string(path).with_context(|| {
                    format!(
                        "cannot read {}, where the analyzer reports a use of `{name}`; nothing was \
                         planned",
                        path.display()
                    )
                })?,
            };
            // Who has it from a module that goes on showing it keeps that path. The new one can be
            // closed to them.
            let here = shown.as_ref().zip(shown_in.as_ref());
            let here = here
                .and_then(|(moved, all)| Some((moved, all, moved.source(path, current.clone())?)));
            let by_others = |(l, c): &Position| {
                let at = offset_of(&current, *l, *c);
                let kept = here.as_ref().zip(at);
                let kept = kept.and_then(|((moved, all, source), at)| moved.keeps(all, source, at));
                by_old |= kept == Some(Kept::ByOld);
                kept.is_some()
            };
            let positions = positions.iter().copied();
            let (by_others, positions): (Vec<Position>, Vec<Position>) =
                positions.partition(by_others);
            // `requalify` passes over a position that does not name the item; such a use would
            // still reach it where it was (#446). Its edits end at each position, so the text it
            // sees there is this one.
            for (l, c) in &positions {
                // Diagnostics name the original on-disk position, not the line after cutting
                // the declaration out of the proposed text.
                let original_line = if path == file && *l >= start {
                    *l + removed
                } else {
                    *l
                };
                let site = format!("{}:{original_line}:{c}", display(root, path));
                match offset_of(&current, *l, *c) {
                    None => unmatched.push(format!("{site} (the position is not in the file)")),
                    Some(at)
                        if !current[at..].starts_with(name.as_str())
                            || current[at + name.len()..]
                                .starts_with(|c: char| c.is_alphanumeric() || c == '_') =>
                    {
                        let why = crate::signature::not_the_name(&current, at, &name);
                        unmatched.push(format!("{site} ({why})"))
                    }
                    Some(_) => {}
                }
            }
            // A `use super::…::name` that already reaches the new module stays as it is.
            let reaches = super_import_reaches(&current, &name, &callers[0].module, &to_module);
            let kept: Vec<(u32, u32)> = if reaches {
                let imports = use_statements(&current);
                positions
                    .iter()
                    .copied()
                    .filter(|(l, c)| {
                        offset_of(&current, *l, *c)
                            .is_none_or(|at| !imports.iter().any(|(s, e)| *s <= at && at < *e))
                    })
                    .collect()
            } else {
                positions.clone()
            };
            let changed = requalify(&current, (&kept, &by_others), &name, &prefix);
            let mut text = changed.text;
            let reaches = reaches || !by_others.is_empty();
            if !reaches && !changed.is_imported {
                let (left, dropped) = drop_private_import(&text, &name);
                text = left;
                for note in dropped {
                    imports.push(format!("{}: {note}", display(root, path)));
                }
            }
            // Only a file that still spells the name on its own needs to import it; one where
            // every use was path-qualified now names the new module inline and needs nothing.
            let has_name = imports_name(&text, &name) || defines(&text, &name);
            if changed.bare > 0 && !has_name {
                let use_line = format!("use {prefix}::{name};");
                text = add_import(&text, &use_line);
                imports.push(format!("{}: added `{use_line}`", display(root, path)));
            }
            rewritten.insert(path.clone(), text);
        }
    }

    if let Some(moved) = &shown {
        let followed = moved.follow(&mut rewritten, by_old);
        for (path, line) in followed.added {
            // The private import that the file has just got became this line.
            let own = line.strip_prefix("pub ").unwrap_or(&line);
            let text = rewritten.get(&path).map_or("", String::as_str);
            if !text.lines().any(|it| it.trim() == own) {
                let own = format!("{}: added `{own}`", display(root, &path));
                imports.retain(|it| *it != own);
            }
            imports.push(format!("{}: added `{line}`", display(root, &path)));
        }
        for path in followed.lost {
            imports.push(format!(
                "{}: a star showed `{name}` to others and no longer does, as nothing can name it in {}",
                display(root, &path),
                display(root, target)
            ));
        }
    }

    for path in by_other_name {
        if !rewritten.contains_key(&path) && !callers.contains(&path) {
            callers.push(path);
        }
    }

    // Declare the module last to preserve import positions.
    if let Some(parent) = &new_module_parent {
        let public = rust_syntax::public(&source_text, decl_start, edition);
        plan.declare(&mut rewritten, target, public)?;
        created = Some((display(root, target), display(root, parent)));
    }

    let (diagnostics, unchecked) = plan
        .check(&budget, remote, root, &rewritten, callers, apply)
        .await?;

    let mut result = Move {
        symbol: name.clone(),
        root: root.to_path_buf(),
        from: display(root, file),
        from_module: from_module.absolute(),
        to: display(root, target),
        to_module: to_module.absolute(),
        new_path: if extracted_inline_mod {
            to_module.absolute()
        } else {
            format!("{}::{name}", to_module.absolute())
        },
        moved_lines: item.lines().count(),
        // A file that has the item from a module that still shows it was checked, and stays.
        rewritten: rewritten
            .into_iter()
            .filter(|(p, t)| !std::fs::read_to_string(p).is_ok_and(|it| it == *t))
            .map(|(p, t)| (p.to_string_lossy().into_owned(), t))
            .collect(),
        imports,
        left_alone,
        unmatched,
        diagnostics,
        unchecked,
        applied: false,
        created,
    };
    super::glob_help::finish(&source_text, &mut result, apply, force)?;
    Ok(result)
}
