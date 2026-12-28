/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::move_item::{Folder, literal, move_folder, ownership::Owner, rebased};

use super::plan::Plan;
use super::types::*;

/// Moves the module whose file is `file` so that its file becomes `target`, with every path to
/// it. Nothing is written; see [`ModuleMove::write`].
pub async fn move_module(
    remote: SocketAddr,
    root: &Path,
    file: &Path,
    target: &Path,
) -> Result<ModuleMove> {
    let plan = Plan::new(root, file, target)?;
    let name = plan.from.segments.last().cloned();
    let name = name.context("crate root cannot move")?;
    let above = plan.transfers.iter().map(|it| plan.graph.parent(&it.old));
    let from: Vec<Owner> = above.collect::<Result<_>>()?;
    let declared = plan.transfers.first().and_then(|it| it.declared.first());
    let declared_at = declared.context("the module has no declaration")?.name_at;
    let to: Vec<Owner> = plan.transfers.iter().map(|it| it.parent.clone()).collect();
    let mut texts: BTreeMap<PathBuf, String> = BTreeMap::new();
    // The declaration leaves the old parent and arrives in the new one.
    super::declarations::transfer(&plan, &mut texts, &name)?;
    let (mut notes, mut removed, mut carried) = (Vec::new(), Vec::new(), Vec::new());
    let mut was: BTreeMap<PathBuf, String> = BTreeMap::new();
    let literal = literal_macros(&plan);
    for (old, new) in &plan.moves {
        let Some(text) = moved_text((&plan, &literal), (old, new), (root, &mut notes))? else {
            carried.push((old.clone(), new.clone()));
            continue;
        };
        texts.insert(new.clone(), text);
        was.insert(new.clone(), crate::move_item::rust_syntax::read(old)?);
        if old != new {
            removed.push(display(root, old));
        }
    }
    notes.extend(relinked(&plan, &mut texts, root));
    for (it, above) in plan.made.iter().flat_map(|it| &it.modules) {
        let name = it.module.segments.last().map_or("", String::as_str);
        notes.push(format!(
            "{} is new, and {} declares `mod {name}`",
            display(root, &it.file),
            display(root, &above.file)
        ));
    }
    for path in texts.keys() {
        crate::move_item::ownership::filesystem::no_links(root, path)?;
    }
    let Plan {
        graph,
        from: old,
        to: new,
        moves,
        ..
    } = plan;
    graph.ensure_unaliased(root, texts.keys().map(PathBuf::as_path))?;
    let folder = Folder {
        graph,
        name: &name,
        from,
        to,
        declared_at,
        moves: &moves,
        texts,
    };
    let followed = move_folder(remote, root, folder).await?;
    notes.extend(followed.notes);
    let mut diagnostics = followed.errors;
    // `force` writes what could not be checked. What leads to the old places is known all the same.
    if let Some(why) = followed.unchecked {
        diagnostics.push(format!("the result was not checked: {why}"));
        let moved = moves.iter().filter(|(old, new)| old != new);
        let moved = moved.map(|(old, new)| (new.clone(), old.clone()));
        let moved: Vec<(PathBuf, PathBuf)> = moved.collect();
        let edits = followed.texts.iter().filter(|(path, _)| is_source(path));
        let edits: Vec<(PathBuf, String)> = edits.map(|(p, t)| (p.clone(), t.clone())).collect();
        let left = crate::diagnostics::places_left_behind(root, &edits, &moved).await;
        diagnostics.extend(left);
    }
    let is_changed = |path: &Path, text: &str| {
        let known = std::fs::read_to_string(path);
        !known.is_ok_and(|it| it == text)
    };
    let rewritten = followed.texts.into_iter();
    let rewritten = rewritten.filter(|(path, text)| is_changed(path, text));
    Ok(ModuleMove {
        module: name,
        root: root.to_path_buf(),
        from_module: old.absolute(),
        to_module: new.absolute(),
        moved: moves
            .iter()
            .filter(|(old, new)| old != new)
            .map(|(old, new)| (display(root, old), display(root, new)))
            .collect(),
        rewritten: rewritten
            .map(|(p, t)| (p.to_string_lossy().into_owned(), t))
            .collect(),
        removed,
        carried,
        was,
        notes,
        unmatched: Vec::new(),
        diagnostics,
        applied: false,
    })
}

/// Lets the `include` macros of all files go on finding what they take in: some of the files with them
/// have another folder now, and some of what they take in has. A note for each file that stays.
fn relinked(plan: &Plan, texts: &mut BTreeMap<PathBuf, String>, root: &Path) -> Vec<String> {
    let to: HashMap<PathBuf, PathBuf> = plan.moves.iter().cloned().collect();
    let files: BTreeSet<&PathBuf> = plan.graph.nodes.iter().map(|it| &it.file).collect();
    let mut notes = Vec::new();
    for old in files {
        let new = to.get(old).unwrap_or(old);
        let known = texts.get(new).cloned();
        let on_disk = || Some(plan.graph.disk.text(old)?.to_string());
        let Some(text) = known.or_else(on_disk) else {
            continue;
        };
        if let Some(text) = crate::diagnostics::relinked(&text, (old, new), &to) {
            texts.insert(new.clone(), text);
            notes.push(format!(
                "{}: an `include` macro has the new path of its file",
                display(root, new)
            ));
        }
    }
    notes
}

/// The macros of the crates that make a text of what they get.
fn literal_macros(plan: &Plan) -> Vec<String> {
    let nodes = plan.graph.nodes.iter().filter(|it| it.scope.start == 0);
    let own = nodes.flat_map(|it| {
        let text = plan.graph.disk.text(&it.file);
        text.map_or(Vec::new(), |text| literal(&text, it.edition))
    });
    let own: BTreeSet<String> = own.collect();
    own.into_iter().collect()
}

fn is_source(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "rs")
}

/// The text of a file that moves, whose paths out of the module start from the crate on. `None` for one
/// that has no text, an image say.
fn moved_text(
    (plan, literal): (&Plan, &[String]),
    (old, new): (&Path, &Path),
    (root, notes): (&Path, &mut Vec<String>),
) -> Result<Option<String>> {
    let text = match std::fs::read_to_string(old) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData && !is_source(old) => {
            return Ok(None);
        }
        Err(error) => {
            return Err(error).with_context(|| format!("cannot read {}", old.display()));
        }
    };
    // A file that no module has is copied as it is.
    let owners = plan.graph.owners(old, None).unwrap_or_default();
    let Some(owner) = owners.first().filter(|_| is_source(old)) else {
        return Ok(Some(text));
    };
    let both = (plan.from.segments.as_slice(), plan.to.segments.as_slice());
    let how = (literal, owner.edition);
    let text = super::beside::repathed(plan, text, (old, new), owner.edition)?;
    let (text, count) = rebased(&text, &owner.module.segments, both, how)?;
    if count > 0 {
        let what = match count {
            1 => "a path".to_string(),
            _ => format!("{count} paths"),
        };
        notes.push(format!(
            "{}: {what} out of the module by `super` {} from `crate` now",
            display(root, new),
            if count == 1 { "starts" } else { "start" }
        ));
    }
    Ok(Some(text))
}
