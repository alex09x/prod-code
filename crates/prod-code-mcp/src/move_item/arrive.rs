/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The new module with the item and with what that needs.

use super::block::{self, Block};
use super::item::first_of;
use super::needs::{
    Closed, Doubt, Line, Moving, Needs, is_in_all_modules, lines, lint_levels, with_lines, without,
};
use super::plan::ItemPlan;
use super::rust_syntax;
use super::world::{By, Named, Place, Target, World, attributes, conditions, is_condition};
use anyhow::{Context, Result};
use ra_ap_syntax::{AstNode, SyntaxNode, ast};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::Path;

/// What the name of an item is.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Shape {
    pub kinds: u8,
    /// It can stand alone in a pattern.
    pub is_constant: bool,
    /// `#[macro_export]` puts it into the root of the crate.
    pub is_exported: bool,
    /// `mod inner { .. }`
    pub is_module: bool,
}

impl Shape {
    pub fn of(item: &Named) -> Self {
        Self {
            kinds: item.kinds,
            is_constant: item.is_constant,
            is_exported: item.is_exported(),
            is_module: item.is_module,
        }
    }
}

/// What comes of it.
pub(super) struct Arrived {
    /// The text of the new module without the item, and with the imports for it.
    pub target: String,
    /// The item, whose paths go on leading where they led.
    pub item: String,
    pub notes: Vec<String>,
    /// Why the item cannot do there what it did.
    pub problems: Vec<String>,
    pub doubts: Vec<Doubt>,
    /// The traits that the compiler can miss, and the paths of the imports that the item went by.
    pub traits: Vec<Line>,
    pub went_by: Vec<String>,
    /// The lint levels of the imports that come along, by the new paths of these.
    pub levels: Vec<(String, Vec<String>)>,
    pub shape: Shape,
    /// `#[cfg(unix)]` of the item, with those of its old module that the new one does not have.
    pub conditions: Vec<String>,
    /// Where a method goes.
    pub block: Option<Block>,
    /// The macros that have to stand before the new module.
    pub macros: Vec<String>,
    /// What the new module cannot have as it is.
    pub closed: Vec<Closed>,
    /// The same for what the item can mean, by its name and with its import.
    pub guesses: Vec<(String, Line, Closed)>,
}

/// The lines `start..=end` of the old file, which are the item that is declared at `line`, for the
/// new one.
pub(super) fn arrive(
    plan: &ItemPlan,
    (old, text): (&Path, &str),
    (new, target): (&Path, &str),
    (name, start, line, end): (&str, u32, u32, u32),
    called: (&str, &str),
    different: &BTreeSet<String>,
) -> Result<Arrived> {
    let texts = [(old, text), (new, target)];
    let texts = texts.map(|(file, text)| (file.to_path_buf(), text.to_string()));
    let world = World::new(&plan.graph, BTreeMap::from(texts), &plan.added);
    let place = |owner: &super::ownership::Owner, file: &Path| {
        let places = world.places(&owner.identity, &owner.module.segments);
        places.into_iter().find(|it| it.file.owner.file == file)
    };
    let old_place = place(&plan.from[0], old).context("the module of the item is not known")?;
    let new_place = place(&plan.to[0], new);
    let new_place = new_place.context("the module that gets the item is not known")?;
    let edition = old_place.file.edition;
    let node = rust_syntax::item_at(text, line, Some(name), edition);
    let node = node.context("the item has no syntax")?;
    let span = rust_syntax::range(&node);
    let mut items = old_place.scope().items.iter();
    let own = items.find(|it| it.span.end == span.end).cloned();
    let method = method(&node, name);
    let is_method = own.is_none();
    let item = own
        .or(method)
        .context("the item is not one of its module")?;
    let here = world.conditions_of(&new_place);
    // Those of its module and of the `cfg_if!` around it, as far as its text does not have them.
    let first = rust_syntax::behind_comments(&node);
    let view = rust_syntax::unwrapped(text, edition);
    let around = view.conditions_at(first);
    let krate = old_place.krate();
    let handing = |it: &String| match rust_syntax::is_known(it) {
        true => None,
        false => Some(plan.graph.handing(krate, it)),
    };
    let is_other = |it: &&String| handing(it).is_some_and(|it| it.is_none());
    let made_by = around.iter().find(is_other).cloned();
    let dress = around.iter().filter_map(|it| handing(it).flatten());
    let dress: Vec<String> = dress.flat_map(|it| it.dress.clone()).collect();
    let mut missing = world.told(krate, around);
    for it in world.conditions_of(&old_place) {
        if !missing.contains(&it) {
            missing.push(it);
        }
    }
    let block = node.ancestors().skip(1).find_map(ast::Item::cast);
    let block = block.filter(|it| matches!(it, ast::Item::Impl(_)));
    let written = ast::Item::cast(node.clone()).into_iter().chain(block);
    let written: Vec<String> = written.flat_map(|it| attributes(&it)).collect();
    let own = ast::AssocItem::cast(node.clone()).map(|it| super::world::attributes(&it));
    let written = [written, own.unwrap_or_default()].concat();
    missing.retain(|it| !here.contains(it) && !written.contains(it));
    let dress: Vec<String> = dress
        .into_iter()
        .filter(|it| !written.contains(it))
        .collect();
    let unknown = missing
        .iter()
        .find(|it| !rust_syntax::is_known(it))
        .cloned();
    missing.retain(|it| rust_syntax::is_known(it));
    let around = [here, conditions(&written).cloned().collect()].concat();
    missing = rust_syntax::without_implied(missing, &around);
    let moving = Moving {
        world: &world,
        old: &old_place,
        new: &new_place,
        item: &item,
        called,
        conditions: &missing,
        different,
        is_placed: false,
    };
    let around = node.ancestors().skip(1).find_map(ast::Impl::cast);
    let around = around.filter(|_| is_method);
    let places = (&old_place, &new_place);
    let known = around
        .as_ref()
        .and_then(|it| block::known(&world, places, it));
    let head = around.filter(|_| known.is_none());
    let mut needs = moving.needs(&node, head.as_ref());
    let head = head.and_then(|it| block::head(text, &it, &missing));
    if let Some(it) = made_by.as_ref().or(unknown.as_ref()) {
        let called_by = rust_syntax::macro_of(it);
        let problem = match made_by.is_some() {
            true => format!(
                "`{name}` is made by `{called_by} {{ .. }}`, and is no item that can move on its own. \
                 Move the whole call by hand"
            ),
            false => format!(
                "`{name}` is only there for what `{called_by}` asks, and no `#[cfg]` can say that in {}",
                called.1
            ),
        };
        needs.problems.push(problem);
    }
    let (target, mut notes) = emptied(&moving, target, &mut needs);
    notes.append(&mut needs.notes);
    let lines = lines(&old_place, &needs.imports);
    let whole = first_of(text, start)..first_of(text, end + 1);
    let (mut of_head, own): (Vec<_>, Vec<_>) = needs.edits.into_iter().partition(|(at, _)| {
        let mut heads = head.iter();
        heads.any(|it| it.span.contains(&at.start))
    });
    let head = head.map(|it| {
        let (at, more) = it.more;
        of_head.push((at..at, more));
        edited(text, it.span, of_head)
    });
    let item_text = edited(text, whole, own);
    // That of `mod inner { .. }` stands further in, and a method does so there too.
    let indent = &item_text[..item_text.len() - item_text.trim_start_matches([' ', '\t']).len()];
    let item_text = match is_method {
        true => item_text.clone(),
        false => {
            let above = view.with_call(text, first_of(text, start)..first_of(text, end + 1));
            above.1 + &super::inline::outdented(&item_text, indent, edition)
        }
    };
    // The `impl` of a method has them.
    let more = match is_method {
        true => Vec::new(),
        false => [missing.as_slice(), &dress].concat(),
    };
    let item_text = super::visibility::with_conditions(&item_text, &more, edition);
    if !missing.is_empty() {
        notes.push(format!(
            "`{}` has {} of its old module",
            item.name,
            missing.join(" ")
        ));
    }
    notes.extend(lines.iter().map(|it| {
        let conditions = it.conditions.iter().map(|it| format!("{it} "));
        format!("carried `{}{}`", conditions.collect::<String>(), it.text)
    }));
    let uses = &old_place.scope().uses;
    let levels = needs.imports.iter().filter_map(|it| {
        let levels: Vec<String> = lint_levels(&uses[it.from?].attributes).cloned().collect();
        let path = it.path.split(" as ").next()?.trim_start_matches("::");
        (!levels.is_empty()).then(|| (path.to_string(), levels))
    });
    let levels = levels.collect();
    let from = needs.imports.iter().filter_map(|it| it.from);
    let from = from.map(|it| uses[it].parts.join("::"));
    let went_by = needs.by_method.iter().chain(&needs.went_by).cloned();
    let went_by = went_by.chain(from).collect();
    let mut all: Vec<String> = conditions(&item.attributes).cloned().collect();
    all.extend(
        missing
            .iter()
            .filter(|it| !item.attributes.contains(it))
            .cloned(),
    );
    let mut written = with_lines(&target, &lines, edition);
    // A new file has the line ends of the old one.
    if target.trim().is_empty() && text.contains("\r\n") {
        written = written.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    let guesses = needs.guesses.into_iter().filter_map(|(it, closed)| {
        let name = it.name.clone()?;
        let line = super::needs::lines(&old_place, &[it]).pop()?;
        Some((name, line, closed))
    });
    Ok(Arrived {
        guesses: guesses.collect(),
        traits: super::needs::lines(&old_place, &needs.traits),
        went_by,
        levels,
        shape: Shape::of(&item),
        target: written,
        item: item_text,
        notes,
        problems: needs.problems,
        doubts: needs.doubts,
        conditions: all,
        block: known.map(Block::Known).or(head.map(Block::New)),
        macros: needs.macros,
        closed: needs.closed,
    })
}

/// A function or a constant in an `impl`. It has no name in its module.
fn method(node: &SyntaxNode, name: &str) -> Option<Named> {
    let own = ast::AssocItem::cast(node.clone())?;
    let around = node.ancestors().find_map(ast::Impl::cast)?;
    let mut attributes = attributes(&around);
    attributes.retain(|it| is_condition(it));
    attributes.extend(super::world::attributes(&own));
    Some(Named {
        name: name.to_string(),
        kinds: 0,
        attributes,
        visibility: None,
        span: rust_syntax::range(node),
        is_constant: false,
        is_module: false,
        krate: None,
        variants: Vec::new(),
        members: Vec::new(),
    })
}

/// The text of the new module without its imports of the item, with a note for each. It can have
/// another thing by that name.
fn emptied(moving: &Moving, target: &str, needs: &mut Needs) -> (String, Vec<String>) {
    let (old, new, item) = (moving.old, moving.new, moving.item);
    let (mut target, mut notes) = (target.to_string(), Vec::new());
    // A method is none of the names of a module.
    let Some(index) = old.scope().items.iter().position(|it| it.span == item.span) else {
        return (target, notes);
    };
    let own = match item.is_module {
        true => format!("{} {}::{}::", old.krate(), old.path(), item.name),
        false => Target::Item(old.clone(), index).key(),
    };
    let mut there = moving.world.lookup(new, &item.name, item.kinds);
    there.retain(|it| !matches!(it.by, By::Star(_) | By::Call | By::Crate));
    let own_conditions: Vec<String> = conditions(&item.attributes)
        .chain(moving.conditions)
        .cloned()
        .collect();
    let mut others = there.iter().filter(|it| it.target.key() != own);
    if others.any(|it| !rust_syntax::exclude(&own_conditions, &it.conditions)) {
        let name = moving.called.1;
        needs
            .problems
            .push(format!("{name} already has another `{}`", item.name));
    }
    let is_known = is_in_all_modules(&item.name, item.kinds);
    if there.is_empty() && is_known && moving.is_used_there(&item.name, &[]) {
        needs.problems.push(format!(
            "`{}` in {} is that of the language, and the item would take its place",
            item.name, moving.called.1
        ));
    }
    let leaf = |by: By, place: &Place| match by {
        By::Import(index) => Some(place.scope().uses[index].leaf.start),
        _ => None,
    };
    let ours = there.iter().filter(|it| it.target.key() == own);
    let mut leaves: Vec<usize> = ours.filter_map(|it| leaf(it.by, new)).collect();
    leaves.sort_unstable();
    leaves.dedup();
    // `use crate::five;` is right wherever that macro stands.
    if item.is_exported() {
        leaves.clear();
    }
    let mut kept = Vec::new();
    // The one of that name for the other builds stays in the old module.
    let here = moving.world.conditions_of(new);
    let twins = old.scope().items.iter().filter(|it| {
        let is_same = it.name == item.name && it.kinds & item.kinds != 0;
        is_same && it.span != item.span
    });
    let twins: Vec<Vec<String>> = twins
        .map(|it| {
            let own = conditions(&it.attributes).cloned().collect();
            rust_syntax::without_implied(own, &here)
        })
        .collect();
    for at in leaves.into_iter().rev() {
        // The import can bring something else in other builds.
        let other = there.iter().find(|it| {
            it.target.key() != own && !it.conditions.is_empty() && leaf(it.by, new) == Some(at)
        });
        let other = other.map(|it| it.conditions.clone());
        let own = there.iter().find(|it| leaf(it.by, new) == Some(at));
        if let Some(By::Import(index)) = own.map(|it| it.by) {
            let import = &new.scope().uses[index];
            let whole = new.file.text[import.visibility_at..import.word].trim();
            let path = import.parts.join("::");
            let start = if import.is_global { "::" } else { "" };
            let own: Vec<String> = conditions(&import.attributes).cloned().collect();
            let twins = twins.iter().map(|it| [own.as_slice(), it].concat());
            for conditions in other.into_iter().chain(twins) {
                if rust_syntax::is_never(&conditions) {
                    continue;
                }
                kept.push(Line {
                    conditions: rust_syntax::without_implied(conditions, &here),
                    text: format!("{whole} use {start}{path};")
                        .trim_start()
                        .to_string(),
                });
            }
        }
        if let Some((text, note)) = without(&target, at, new.file.edition) {
            target = text;
            notes.push(note);
        }
    }
    let target = with_lines(&target, &kept, new.file.edition);
    (target, notes)
}

/// The part `whole` of `text` with the `edits` in it.
fn edited(text: &str, whole: Range<usize>, mut edits: Vec<(Range<usize>, String)>) -> String {
    edits.sort_by_key(|(range, _)| range.start);
    edits.dedup();
    let mut out = text[whole.clone()].to_string();
    for (range, by) in edits.into_iter().rev() {
        out.replace_range(range.start - whole.start..range.end - whole.start, &by);
    }
    out.trim_end_matches(['\n', '\r']).to_string()
}
