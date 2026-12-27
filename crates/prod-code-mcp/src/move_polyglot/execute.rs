/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::move_item::Move;
use crate::parameter_object::Language;

use super::callers::rewrite_caller_imports_checked;
use super::decl::{resolve_polyglot_decl_span, with_doc_comment_polyglot};
use super::finish::{Plan, finish};
use super::go_imports::remove_unused_go_imports;
use super::imports::{carry_imports_polyglot, update_source_imports};
use super::specifiers::{display, is_compatible_language_family};
use super::target::{
    check_target_collision, cpp_move_target_is_implementation, format_item_for_target,
    initial_file_header,
};
use super::uses::{files_using, goes_by_file, imports_from};
use super::{js, py};

/// Plans the move of what is declared at a line and a column of one file to another one.
type Planner = fn(&Path, &Path, &Path, (u32, u32)) -> Result<Plan>;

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
    // `./src/../src/b.js` is `src/b.js`.
    let [file, target] = [file, target].map(crate::move_item::ownership::normalize);
    let (file, target) = (file.as_path(), target.as_path());
    anyhow::ensure!(
        file != target,
        "the item is already in {}",
        display(root, target)
    );

    let lang = Language::of(file)
        .with_context(|| format!("unsupported source language for {}", file.display()))?;
    let target_lang = Language::of(target)
        .with_context(|| format!("unsupported target language for {}", target.display()))?;

    anyhow::ensure!(
        is_compatible_language_family(lang, target_lang),
        "cannot move between incompatible languages ({} and {})",
        lang.fence(),
        target_lang.fence()
    );
    if cpp_move_target_is_implementation(lang, target) {
        anyhow::bail!(
            "cannot move a C/C++ declaration into an implementation file: callers cannot safely include a `.cpp`/`.c` file; move it to a header instead"
        );
    }

    // These go by their syntax trees.
    let by_tree = match lang {
        Language::TypeScript | Language::JavaScript => Some(js::plan as Planner),
        Language::Python => Some(py::plan as Planner),
        _ => None,
    };
    if let Some(planner) = by_tree {
        let (at, paths) = ((line, col), [root, file, target].map(Path::to_path_buf));
        // A sum of some thousand parts is a tree of that depth.
        const STACK: usize = 256 << 20;
        let (tell, told) = tokio::sync::oneshot::channel();
        let thread = std::thread::Builder::new().stack_size(STACK);
        thread.spawn(move || {
            let [root, file, target] = &paths;
            let _ = tell.send(planner(root, file, target, at));
        })?;
        let plan = told
            .await
            .context("the plan of the move did not come to its end")??;
        return finish(remote, root, (file, target), plan, apply, force).await;
    }

    let source_text =
        std::fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?;

    let target_existed = target.exists();
    let target_text = if target_existed {
        std::fs::read_to_string(target)
            .with_context(|| format!("cannot read {}", target.display()))?
    } else {
        initial_file_header(target, target_lang)
    };

    let symbols = crate::move_item::document_symbols(remote, root, file)
        .await
        .ok();
    let (name, decl_start, decl_end) =
        resolve_polyglot_decl_span(symbols.as_ref(), &source_text, line, lang)?;

    let start = with_doc_comment_polyglot(&source_text, decl_start, lang);
    let (source_new_cut, item_raw) = crate::move_item::cut(&source_text, start, decl_end);

    // A member moved alone would become a free declaration outside its type, and the preview
    // would still call it clean (#1978); it goes into an extension of its type instead (#2040).
    let member_of = if lang == Language::Swift
        && super::swift_member::is_member_at_line(&source_text, decl_start)
    {
        let path = super::swift_extension::member_destination(&source_text, decl_start, &item_raw)
            .map_err(|reason| {
                anyhow::anyhow!(
                    "cannot move `{name}` into an extension of its type in {}: {reason}. Nothing was written",
                    display(root, target)
                )
            })?;
        Some(path)
    } else {
        None
    };

    if target_existed && member_of.is_none() {
        check_target_collision(&target_text, &name, target_lang)?;
    }
    let source_new_cut = match lang {
        Language::Go => remove_unused_go_imports(&source_new_cut),
        _ => source_new_cut,
    };
    let item = format_item_for_target(&item_raw, lang);

    let (target_with_carried, carried_notes) =
        carry_imports_polyglot(&source_text, &item, &target_text, lang);

    let target_new = if let Some(path) = &member_of {
        super::swift_extension::insert_member(&target_with_carried, path, &item)
    } else if target_with_carried.trim().is_empty() {
        format!("{}\n", item.trim())
    } else {
        crate::move_item::append_item(&target_with_carried, &item)
    };

    // A member's callers name its type, not the file it is declared in.
    let workspace_sources = if member_of.is_some() {
        Vec::new()
    } else {
        crate::signature_polyglot::collect_workspace_sources(root, lang)
    };

    // A member is still reached through its type, which stays where it is: no import changes.
    let (source_new, source_import_note) = if member_of.is_some() {
        (source_new_cut, None)
    } else {
        update_source_imports(&source_new_cut, &name, file, target, root, lang)?
    };

    let mut rewritten: BTreeMap<PathBuf, String> = BTreeMap::new();
    rewritten.insert(file.to_path_buf(), source_new);
    rewritten.insert(target.to_path_buf(), target_new);

    let mut import_notes = Vec::new();
    for note in carried_notes {
        import_notes.push(format!("{}: {note}", display(root, target)));
    }
    if let Some(note) = source_import_note {
        import_notes.push(format!("{}: {note}", display(root, file)));
    }

    let is_followed = member_of.is_none() && goes_by_file(lang, file, target);
    let listed = match is_followed {
        true => files_using(remote, root, file, (&source_text, decl_start, &name)).await,
        false => Default::default(),
    };
    // They use the item, and their imports stay as they are.
    let mut untouched = Vec::new();
    for src in workspace_sources {
        if src == file || src == target {
            continue;
        }
        let Ok(caller_text) = std::fs::read_to_string(&src) else {
            continue;
        };
        let has_import = imports_from(&caller_text, &name, file, lang);
        let followed =
            rewrite_caller_imports_checked(&caller_text, &name, &src, file, target, root, lang)?;
        if let Some((rewritten_caller, note)) = followed {
            import_notes.push(format!("{}: {note}", display(root, &src)));
            rewritten.insert(src, rewritten_caller);
        } else if is_followed && (listed.contains(&src) || has_import) {
            untouched.push(src);
        }
    }
    let plan = Plan {
        name,
        member_of,
        moved_lines: (decl_end - start + 1) as usize,
        texts: rewritten,
        notes: import_notes,
        problems: Vec::new(),
        untouched,
        known: Default::default(),
    };
    finish(remote, root, (file, target), plan, apply, force).await
}
