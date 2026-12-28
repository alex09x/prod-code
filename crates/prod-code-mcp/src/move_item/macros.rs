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
use super::needs::{import_at, names, negated, without};
use super::ownership::Owner;
use super::rust_syntax::{item_start, parse, range, unwrapped};
use super::visibility;
use super::world::{By, Found, MACRO, Named, Place, Target, Use, World, module_at, scopes};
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
    for owner in &job.plan.to {
        put_before_in(job, owner, written);
    }
}

/// Whether the item of the module at `parent` gives a macro of the name to all code behind it.
fn gives(world: &World, parent: &Place, item: &Named, name: &str) -> bool {
    (item.is_by_order() && item.name == name) || world.brings_macro(parent, item, name)
}

/// The line `mod name;` of the module when it can stand behind the others there.
fn movable<'p>(parent: &'p Place, name: &str) -> Option<&'p Named> {
    let items = &parent.scope().items;
    let mut own = items.iter().filter(|it| it.is_module && it.name == name);
    // One of several is for some builds, and so is one in what a macro gets.
    let (Some(module), None) = (own.next(), own.next()) else {
        return None;
    };
    let (text, edition) = (&parent.file.text, parent.file.edition);
    let shows = |it: &String| it.contains("macro_use");
    let is_line = text[module.span.clone()].ends_with(';');
    let top = parse(text, edition);
    let mut top = top.syntax().children();
    let is_plain = is_line && !module.attributes.iter().any(shows);
    (is_plain && top.any(|it| range(&it).end == module.span.end)).then_some(module)
}

/// Whether the module `new` can have a macro of the name by its place, when one of the lines on the way to
/// it goes behind that.
pub(super) fn can_stand_behind(world: &World, new: &Place, name: &str) -> bool {
    let path = new.module();
    (0..path.len()).any(|end| {
        let parents = world.places(new.krate(), &path[..end]);
        parents.iter().any(|parent| {
            let items = &parent.scope().items;
            let mut own = items.iter().filter(|it| gives(world, parent, it, name));
            // The line of a new module comes last.
            let is_new = !items.iter().any(|it| it.is_module && it.name == path[end]);
            own.next().is_some() && (is_new || movable(parent, &path[end]).is_some())
        })
    })
}

/// The same in one crate.
fn put_before_in(job: &Job, owner: &Owner, written: &mut Written) {
    // A module that goes with its files has a line of its own as well.
    let own = job.plan.later.iter().map(|_| job.name.clone());
    let path: Vec<String> = owner.module.segments.iter().cloned().chain(own).collect();
    for end in 0..path.len() {
        let world = job.plan.after(&written.texts);
        for parent in world.places(&owner.identity, &path[..end]) {
            let file = &parent.file.owner.file;
            let is_top = parent.scope().span.start == 0;
            let Some(text) = world.text(file).filter(|_| is_top) else {
                continue;
            };
            let items = &parent.scope().items;
            let own = items.iter().filter_map(|it| {
                let is_it = |name: &&String| gives(&world, &parent, it, name);
                Some((it, written.macros.iter().find(is_it)?))
            });
            let Some((last, called)) = own.max_by_key(|(it, _)| it.span.end) else {
                continue;
            };
            let module = movable(&parent, &path[end]);
            let Some(module) = module.filter(|it| it.span.end <= last.span.start) else {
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
            let macros = &written.macros;
            let put = super::module::declare_lines_behind(&rest, own.trim(), macros, job.edition);
            let note = format!(
                "{}: `mod {name};` stands behind `{called}!` now, which {} calls",
                job.called(file),
                if job.plan.later.is_some() {
                    "the module"
                } else {
                    "the item"
                }
            );
            written.notes.push(note);
            written.texts.insert(file.clone(), put);
        }
    }
}

/// Lets the code of the new file go on calling the macro above its new place, which it did by the old
/// one: with `crate::five!` for an exported one, and with `pub(crate) use five;` for another one.
pub(super) fn called_above(job: &Job, conditions: &[String], written: &mut Written) -> Option<()> {
    let text = written.texts.get(job.target)?;
    let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let item = written.item.replace("\r\n", "\n").replace('\n', ending);
    let end = text.find(&item)?;
    let owner = &job.plan.to[0];
    let (before, after) = (job.plan.before(), job.plan.after(&written.texts));
    let now = after.top(owner)?.siblings();
    let was = before.places(&owner.identity, &owner.module.segments);
    let was = was
        .into_iter()
        .find(|it| it.file.owner.file == job.target)?;
    let was = was.siblings();
    let tree = unwrapped(text, job.edition).tree;
    let code = names(tree.syntax(), &|_| false);
    let calls = code.used.iter().filter(|it| {
        let is_it = it.parts.len() == 1 && it.parts[0] == job.name && !it.is_global;
        is_it && it.is_called(&code) && it.places[0] < end
    });
    let has_all = |at: usize, is_it: &dyn Fn(&Found) -> bool| {
        let own = module_at(&now, at).map(|it| it.module());
        let place = own.and_then(|own| was.iter().find(|it| it.module() == own));
        let all = place.map(|it| before.lookup(it, &job.name, MACRO));
        all.is_some_and(|all| !all.is_empty() && all.iter().all(is_it))
    };
    let from = &job.plan.from[0];
    let is_old = |it: &Found| match &it.target {
        Target::Item(home, _) => {
            let is_plain = |it: &Named| it.is_by_order() && !it.is_exported();
            it.target.item().is_some_and(is_plain)
                && home.krate() == from.identity
                && home.module() == from.module.segments
        }
        _ => false,
    };
    let is_top = |at: usize| module_at(&now, at).is_some_and(|it| it.scope().span.start == 0);
    let mut own = calls.clone().map(|it| it.places[0]);
    if own.any(|it| is_top(it) && has_all(it, &is_old)) && !is_shown(job, written) {
        let texts = shown(job, conditions, &written.item, written.texts.clone())?;
        written.texts = texts;
        return Some(());
    }
    let is_exported =
        |it: &Found| it.by == By::Crate && it.target.item().is_some_and(Named::is_exported);
    let calls = calls.filter(|it| has_all(it.places[0], &is_exported));
    let mut places: Vec<usize> = calls.map(|it| it.places[0]).collect();
    places.sort_unstable();
    places.dedup();
    let mut out = text.clone();
    for at in places.into_iter().rev() {
        out.insert_str(at, "crate::");
    }
    written.texts.insert(job.target.to_path_buf(), out);
    Some(())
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
