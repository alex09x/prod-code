/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A macro without `#[macro_export]`, which others have by its place in the crate or by an import
//! beside it.

use super::execute::{Job, Written};
use super::needs::{import_at, negated, without};
use super::rust_syntax::{declarations, item_start, parse, range};
use super::visibility;
use super::world::{MACRO, Use, World, scopes};
use ra_ap_syntax::AstNode;
use std::collections::BTreeMap;
use std::path::PathBuf;

type Texts = BTreeMap<PathBuf, String>;

/// Lets `pub(crate) use five;` go with the macro `five`, which is there under these `conditions`:
/// others have it by that. `path` is the one of its new module.
pub(super) fn take_along(
    job: &Job,
    conditions: &[String],
    path: &str,
    written: &mut Written,
) -> Option<()> {
    let old = written.texts.get(job.file)?;
    let mut rest = old.clone();
    let scopes = scopes(old, &[], job.edition);
    let mut items = scopes.iter().flat_map(|it| &it.items);
    let has_twin = items.any(|it| it.name == job.name && it.kinds == MACRO);
    let uses = scopes.iter().flat_map(|it| &it.uses);
    let is_it = |it: &&Use| it.parts.len() == 1 && it.parts[0] == job.name;
    let own = uses.filter(|it| it.visibility.is_some()).filter(is_it);
    let own: Vec<&Use> = own.collect();
    let plain = own.iter().find(|it| it.local.as_ref() == Some(&job.name));
    let line = match plain {
        // The one for other builds stays with that line, and shows those of this one.
        Some(it) if has_twin => {
            let others = all_but(conditions)?;
            let visibility = it.visibility.as_deref()?;
            let own = attributes(&it.attributes);
            let name = &job.name;
            let when = attributes(conditions);
            let line = format!("{own}{visibility} use {name};");
            let there = format!("{own}{when}{visibility} use {path}::{name};");
            let lines = import_at(old, it.leaf.start, job.edition)?;
            let ending = if old.contains("\r\n") { "\r\n" } else { "\n" };
            let below = &old[..lines.end][old[..lines.end].trim_end().len()..];
            let both = format!("{others}\n{line}\n{there}").replace('\n', ending);
            let both = format!("{both}{below}");
            match it.is_alone {
                true => rest.replace_range(lines, &both),
                false => {
                    (rest, _) = without(old, it.leaf.start, job.edition)?;
                    rest.insert_str(lines.start, &both);
                }
            }
            line
        }
        Some(it) if it.is_alone => {
            let lines = import_at(old, it.leaf.start, job.edition)?;
            let line = old[lines.clone()].trim().to_string();
            rest.replace_range(lines, "");
            line
        }
        // `{five, six}` lets one go, and `five as cinq` leads to the new module.
        _ => {
            if let Some(it) = plain {
                (rest, _) = without(old, it.leaf.start, job.edition)?;
            }
            let it = plain.or(own.first())?;
            let visibility = it.visibility.as_deref()?;
            let own = attributes(&it.attributes);
            format!("{own}{visibility} use {};", job.name)
        }
    };
    let more = conditions.iter().filter(|it| !line.contains(it.as_str()));
    let more: Vec<String> = more.cloned().collect();
    let line = visibility::with_conditions(&line, &more, job.edition);
    let (from, to) = (&job.plan.from[0].module, &job.plan.to[0].module);
    let modules = (from.segments.as_slice(), to.segments.as_slice());
    let line = visibility::elsewhere(&line, modules, false, job.edition).unwrap_or(line);
    let text = below(written.texts.get(job.target)?, &written.item, &line)?;
    written.texts.insert(job.file.to_path_buf(), rest);
    written.texts.insert(job.target.to_path_buf(), text);
    Some(())
}

/// Lets `mod x;` on the way to the new place of the item stand behind the macros that the item has by
/// their places. That of a new module does so already.
pub(super) fn put_before(job: &Job, written: &mut Written) {
    if written.macros.is_empty() {
        return;
    }
    let owner = &job.plan.to[0];
    let path = &owner.module.segments;
    for end in 0..path.len() {
        let world = World::new(&job.plan.graph, written.texts.clone(), &job.plan.added);
        for parent in world.places(&owner.identity, &path[..end]) {
            let file = &parent.file.owner.file;
            let is_top = parent.scope().span.start == 0;
            let Some(text) = world.text(file).filter(|_| is_top) else {
                continue;
            };
            let items = &parent.scope().items;
            let own = items.iter().filter_map(|it| {
                let is_it = |name: &&String| {
                    (it.is_by_order() && it.name == **name) || world.brings_macro(&parent, it, name)
                };
                Some((it, written.macros.iter().find(is_it)?))
            });
            let Some((last, called)) = own.max_by_key(|(it, _)| it.span.end) else {
                continue;
            };
            let mut modules = items.iter().filter(|it| {
                let gives = |it: &String| it.contains("macro_use");
                let is_it = it.is_module && it.name == path[end] && it.span.end <= last.span.start;
                is_it && !it.attributes.iter().any(gives) && text[it.span.clone()].ends_with(';')
            });
            // One of several is for some builds, and so is one in what a macro gets.
            let is_one = items
                .iter()
                .filter(|it| it.is_module && it.name == path[end])
                .count()
                == 1;
            let top = parse(&text, job.edition)
                .syntax()
                .children()
                .map(|it| range(&it).end);
            let top: Vec<usize> = top.collect();
            let module = modules
                .next()
                .filter(|it| is_one && top.contains(&it.span.end));
            let Some(module) = module else {
                continue;
            };
            let line = |at: usize| text[..at].matches('\n').count() as u32 + 1;
            let line = line(module.span.end - 1);
            let start = item_start(&text, line, Some(&module.name), job.edition);
            let (mut rest, own) = super::item::cut(&text, start, line);
            // One blank line of the two that were around it is enough.
            let at = super::item::first_of(&rest, start);
            let is_blank = |it: Option<&str>| it.is_none_or(|it| it.trim().is_empty());
            if is_blank(rest[..at].lines().last()) && is_blank(rest[at..].lines().next()) {
                let end = rest[at..].find('\n').map_or(rest.len(), |it| at + it + 1);
                rest.replace_range(at..end, "");
            }
            let name = module.name.as_str();
            let put =
                super::module::declare_module_behind(&rest, name, "", &written.macros, job.edition);
            let declared = declarations(&put, 0..put.len(), job.edition);
            let Some(declared) = declared.into_iter().find(|it| it.name == name) else {
                continue;
            };
            let mut put = put;
            put.replace_range(declared.span, own.trim());
            let note = format!(
                "{}: `mod {name};` stands behind `{called}!` now, which the item calls",
                job.called(file)
            );
            written.notes.push(note);
            written.texts.insert(file.clone(), put);
        }
    }
}

/// Whether an import beside the macro gives it a path.
pub(super) fn is_shown(job: &Job, written: &Written) -> bool {
    let text = written.texts.get(job.target).map_or("", String::as_str);
    let scopes = scopes(text, &[], job.edition);
    let mut uses = scopes.iter().take(1).flat_map(|it| &it.uses);
    uses.any(|it| it.parts.len() == 1 && it.parts[0] == job.name)
}

/// The attributes, each on its line.
fn attributes(all: &[String]) -> String {
    all.iter().map(|it| format!("{it}\n")).collect()
}

/// `#[cfg(not(unix))]` for `#[cfg(unix)]`.
fn all_but(conditions: &[String]) -> Option<String> {
    if let [one] = conditions {
        return negated(one);
    }
    let inside = conditions.iter().map(|it| {
        let inside = it.strip_prefix("#[cfg(")?.strip_suffix(")]")?;
        Some(inside.trim().to_string())
    });
    let inside: Vec<String> = inside.collect::<Option<_>>()?;
    (!inside.is_empty()).then(|| format!("#[cfg(not(all({})))]", inside.join(", ")))
}

/// The texts with such an import below the macro `item`, for those who cannot have it by its place.
pub(super) fn shown(
    job: &Job,
    conditions: &[String],
    item: &str,
    mut texts: Texts,
) -> Option<Texts> {
    let line = format!("{}pub(crate) use {};", attributes(conditions), job.name);
    let text = below(texts.get(job.target)?, item, &line)?;
    texts.insert(job.target.to_path_buf(), text);
    Some(texts)
}

/// `text` with the line below the item.
fn below(text: &str, item: &str, line: &str) -> Option<String> {
    let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let with_ending = |it: &str| it.replace("\r\n", "\n").replace('\n', ending);
    let (item, line) = (with_ending(item), with_ending(line));
    let end = text.find(&item)? + item.len();
    let mut text = text.to_string();
    text.insert_str(end, &format!("{ending}{line}"));
    Some(text)
}
