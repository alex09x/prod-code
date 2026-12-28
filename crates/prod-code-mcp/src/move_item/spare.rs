/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Whether an import can go. The compiler knows for one build that nothing uses it, and the code for
//! the others has to go on without it too.

mod block;
mod links;
mod lost;
mod needs;

use super::needs::{Line, lint_levels, with_lines_in, without};
use super::ownership::Owner;
use super::plan::ItemPlan;
use super::rust_syntax::{Condition, condition_of, line_start, range, unwrapped, without_implied};
use super::world::{By, Found, Place, TYPE, Target, Use, World, conditions};
pub(super) use block::spare_in_blocks;
use lost::shows_all;
pub(super) use needs::Need;
use ra_ap_syntax::{AstNode, Edition, ast};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

type Texts = BTreeMap<PathBuf, String>;

/// The most modules whose paths are all looked at.
const MOST_MODULES: usize = 500;

/// Whether a module is there for the tests alone.
fn is_for_tests(place: &Place) -> bool {
    let test = Condition::Atom("test".to_string());
    condition_of(place.conditions()).implies(&test)
}

/// An import in a module of a file.
pub(super) struct Import<'i> {
    pub file: &'i Path,
    pub module: &'i [String],
    /// The number of the module among those of its path in the file: `#[cfg(unix)] mod sys` can have
    /// one for the others beside it.
    pub twin: usize,
    pub one: &'i Use,
}

impl Import<'_> {
    /// The import as it was before the move, with its module. One of what has moved had another path. The
    /// second world has the files as the move leaves them.
    pub fn old(&self, plan: &ItemPlan, (before, after): (&World, &World)) -> Option<(Place, Use)> {
        let file = plan.was_at(self.file);
        let module = plan.was_module(self.file, self.module);
        let was = Import {
            file,
            module: &module,
            ..*self
        };
        let place = was.place(before)?;
        let uses = &place.scope().uses;
        let same = |it: &&Use| it.parts == self.one.parts && it.local == self.one.local;
        let one = uses.iter().find(same).or_else(|| match &self.one.local {
            Some(name) => uses.iter().find(|it| it.local.as_ref() == Some(name)),
            None => {
                let is = self.place(after)?;
                let stars = is.scope().uses.iter().filter(|it| it.local.is_none());
                let stars: Vec<&Use> = stars.collect();
                let start = self.one.leaf.start;
                let index = stars.iter().position(|it| it.leaf.start == start)?;
                let old: Vec<&Use> = uses.iter().filter(|it| it.local.is_none()).collect();
                old.get(index).copied().filter(|_| old.len() == stars.len())
            }
        });
        let one = one?.clone();
        Some((place, one))
    }

    /// The code that went by it before the move. `None` when it was not there.
    pub fn needs_before(&self, plan: &ItemPlan, worlds: (&World, &World)) -> Option<Vec<Need>> {
        let (place, one) = self.old(plan, worlds)?;
        let before = worlds.0;
        let own = Import {
            file: plan.was_at(self.file),
            module: place.module(),
            one: &one,
            ..*self
        };
        let (text, _) = without(&place.file.text, one.leaf.start, place.file.edition)?;
        let texts = Texts::from([(own.file.to_path_buf(), text)]);
        let after = World::new(&plan.graph, texts, &[]);
        Some(own.needs(before, &after, before))
    }

    /// Whether it is a star that brought the item called `name`.
    pub fn brought(&self, plan: &ItemPlan, before: &World, name: &str) -> bool {
        let Some(place) = self.place(before) else {
            return false;
        };
        let mut was = super::callers::keys(&plan.from, name, false);
        was.extend(super::callers::keys(&plan.from, name, true));
        before.lookup(&place, name, u8::MAX).iter().any(|it| {
            let by = match it.by {
                By::Star(index) => &place.scope().uses[index],
                _ => return false,
            };
            by.parts == self.one.parts && was.contains(&it.target.key())
        })
    }

    /// Whether others can name something by it in the first world, and not in the second one.
    pub fn is_shown(&self, with: &World, without: &World) -> bool {
        if self.one.visibility.is_none() {
            return false;
        }
        let names = self.names(with);
        if names.is_none() && with.nodes().count() > MOST_MODULES {
            return true;
        }
        let own = with.nodes_of(self.file);
        let own: BTreeSet<&str> = own.map(|it| it.identity.as_str()).collect();
        let mut own = own.iter();
        own.any(|it| !shows_all(it, names.as_ref(), with, without))
    }

    /// The texts with the import for the builds with this `condition` alone.
    pub fn under(
        &self,
        condition: &Condition,
        (with, without): (&World, &Texts),
        edition: Edition,
    ) -> Option<(Texts, String)> {
        let start = if self.one.is_global { "::" } else { "" };
        let path = self.one.parts.join("::");
        let name = self.one.local.as_deref();
        let is_plain = name == self.one.parts.last().map(String::as_str);
        let name = match name {
            Some(name) if !is_plain => format!(" as {name}"),
            Some(_) => String::new(),
            None => "::*".to_string(),
        };
        let own = self.one.visibility.iter().map(|it| format!("{it} "));
        let new = format!("#[cfg({condition})]");
        let known = conditions(&self.one.attributes).cloned();
        // `any(test, unix)` says less than `unix`.
        let all = without_implied([new.clone()].into_iter().chain(known).collect(), &[]);
        let levels = lint_levels(&self.one.attributes).cloned();
        let line = Line {
            text: format!("{}use {start}{path}{name};", own.collect::<String>()),
            conditions: all.into_iter().chain(levels).collect(),
        };
        let text = without.get(self.file)?;
        if let Some((whole, line)) = self.kept(with, &line) {
            let note = format!("`{line}` is there for `{new}` only");
            let mut texts = without.clone();
            texts.insert(self.file.to_path_buf(), whole);
            return Some((texts, note));
        }
        let body = self.body(text, edition)?;
        let note = format!(
            "`{}` is there for `{}` only",
            line.text,
            line.conditions.concat()
        );
        let mut texts = without.clone();
        texts.insert(
            self.file.to_path_buf(),
            with_lines_in(text, body, &[line], edition),
        );
        Some((texts, note))
    }

    /// The text of its file with the conditions of `line` in front of the import, when that stands alone.
    /// Its comments and its attributes stay with it.
    fn kept(&self, with: &World, line: &Line) -> Option<(String, String)> {
        let text = with.text(self.file).filter(|_| self.one.is_alone)?;
        let at = self.one.span.start;
        let start = line_start(&text, at);
        let indent = text[start..at]
            .trim()
            .is_empty()
            .then(|| &text[start..at])?;
        let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let known = &self.one.attributes;
        let new = line.conditions.iter().filter(|it| !known.contains(it));
        let new: String = new.map(|it| format!("{it}{ending}{indent}")).collect();
        let mut own = text[at..self.one.word].to_string();
        for gone in conditions(known).filter(|it| !line.conditions.contains(it)) {
            let from = own.find(gone.as_str())?;
            let behind = &own[from + gone.len()..];
            let end = own.len() - behind.trim_start().len();
            own.replace_range(from..end, "");
        }
        let (above, rest) = (&text[..at], &text[self.one.word..]);
        let statement = &text[self.one.word..self.one.span.end];
        Some((format!("{above}{new}{own}{rest}"), statement.to_string()))
    }

    /// Where the body of its module starts in the `text` of the file.
    fn body(&self, text: &str, edition: Edition) -> Option<usize> {
        let depth = self.module.len();
        let top = super::world::scopes(text, &[], edition).into_iter().next();
        if top.filter(|_| depth == 0).is_some() {
            return Some(0);
        }
        let module = self.module.last()?;
        let tree = unwrapped(text, edition).tree;
        let modules = tree.syntax().descendants().filter_map(ast::Module::cast);
        let mut lists = modules.filter_map(|it| {
            let is_it = ast::HasName::name(&it).is_some_and(|it| it.text() == module);
            it.item_list().filter(|_| is_it)
        });
        Some(lists.next().map_or(0, |it| range(it.syntax()).start))
    }

    /// The texts with the import in the tests of its file, when the code of `needs` stands there. The
    /// compiler warned of it from then on in every build without tests.
    pub fn in_tests(
        &self,
        plan: &ItemPlan,
        needs: &[Need],
        (with, texts): (&World, &Texts),
    ) -> Option<(Texts, String)> {
        let name = self.one.local.as_ref();
        let name = name.filter(|_| self.one.visibility.is_none())?;
        let is_inner = |it: &Need| {
            let is_below = it.module.len() > self.module.len();
            it.file == self.file && is_below && it.module.starts_with(self.module)
        };
        if needs.is_empty() || !needs.iter().all(is_inner) {
            return None;
        }
        let world = |texts: &Texts| plan.after(texts);
        let without = world(texts);
        let is_outer = |it: &&Need| {
            let mut others = needs.iter().map(|it| &it.module);
            !others.any(|other| other.len() < it.module.len() && it.module.starts_with(other))
        };
        let modules: BTreeSet<&Vec<String>> =
            needs.iter().filter(is_outer).map(|it| &it.module).collect();
        let owner = self
            .owners(with)
            .into_iter()
            .find(|it| it.file == self.file)?;
        let mut outer: Vec<Place> = Vec::new();
        for module in modules {
            let mut places = without.places(&owner.identity, module).into_iter();
            outer.push(places.find(|it| it.file.owner.file == self.file)?);
        }
        if !outer.iter().all(is_for_tests) {
            return None;
        }
        // Each line moves what is behind it.
        outer.sort_by_key(|it| std::cmp::Reverse(it.scope().span.start));
        let from = self.place(with)?;
        let mut text = texts.get(self.file)?.clone();
        for place in &outer {
            let path = self.path_in(place, (&from, with), &without)?;
            let last = path.rsplit("::").next();
            let path = match last == Some(name) {
                true => path,
                false => format!("{path} as {name}"),
            };
            let own = conditions(&self.one.attributes).cloned();
            let line = Line {
                conditions: own
                    .chain(lint_levels(&self.one.attributes).cloned())
                    .collect(),
                text: format!("use {path};"),
            };
            let at = place.scope().span.start;
            text = with_lines_in(&text, at, &[line], place.file.edition);
        }
        let mut texts = texts.clone();
        texts.insert(self.file.to_path_buf(), text);
        let module = outer.last()?.module().last()?.clone();
        let note = format!("`{name}` is imported in `mod {module}`, which alone uses it now");
        let after = self.needs(with, &world(&texts), with);
        let is_done = after.iter().all(|it| it.is_guess);
        is_done.then_some((texts, note))
    }

    /// The path of the import for a module in that of the import, which is `from`.
    fn path_in(
        &self,
        place: &Place,
        (from, with): (&Place, &World),
        without: &World,
    ) -> Option<String> {
        let keys = |found: Vec<Found>| -> BTreeSet<String> {
            found.iter().map(|it| it.target.key()).collect()
        };
        let is_global = self.one.is_global;
        let was = keys(with.follow(from, &self.one.parts, is_global, u8::MAX));
        let up = place.module().len() - from.module().len();
        let own = self.one.parts.iter().filter(|it| *it != "self").cloned();
        let above = std::iter::repeat_n("super".to_string(), up).chain(own);
        let mut ways = [above.collect(), self.one.parts.clone()];
        if is_global || self.one.parts[0] == "crate" {
            ways.reverse();
        }
        let mut ways = ways.into_iter();
        let way = ways.find(|it| keys(without.follow(place, it, is_global, u8::MAX)) == was)?;
        let start = if is_global { "::" } else { "" };
        Some(format!("{start}{}", way.join("::")))
    }

    /// The names that it brings. `None` when nobody here can tell them, or for all of a star.
    fn names(&self, world: &World) -> Option<BTreeSet<String>> {
        match &self.one.local {
            Some(name) => Some(BTreeSet::from([name.clone()])),
            None if self.one.visibility.is_none() => None,
            None => self.names_by_star(world),
        }
    }

    /// The files that can see the import.
    fn owners<'w>(&self, world: &'w World) -> Vec<&'w Owner> {
        let own = world.nodes_of(self.file);
        let own: BTreeSet<&str> = own.map(|it| it.identity.as_str()).collect();
        let is_private = self.one.visibility.is_none();
        let sees = |it: &&Owner| {
            let is_below = it.module.segments.starts_with(self.module);
            it.file == self.file || !is_private || (is_below && own.contains(it.identity.as_str()))
        };
        let nodes = world.nodes().filter(|it| it.scope.start == 0);
        nodes.filter(sees).collect()
    }

    /// The module of the import in the first crate that has its file.
    fn place(&self, world: &World) -> Option<Place> {
        let all = self.places(world);
        let krate = all.first()?.krate().to_string();
        let mut own = all.iter().filter(|it| it.krate() == krate);
        own.nth(self.twin).or(all.first()).cloned()
    }

    /// The module of the import in a world, once for each crate that has the file.
    fn places(&self, world: &World) -> Vec<Place> {
        let nodes = world.nodes_of(self.file);
        let own: BTreeSet<&str> = nodes.map(|it| it.identity.as_str()).collect();
        let places = own.iter().flat_map(|it| world.places(it, self.module));
        places
            .filter(|it| it.file.owner.file == self.file)
            .collect()
    }

    /// The names that a star can bring its module. `None` when nothing here tells them all.
    fn names_by_star(&self, world: &World) -> Option<BTreeSet<String>> {
        let mut names = BTreeSet::new();
        for place in self.places(world) {
            let found = world.follow(&place, &self.one.parts, self.one.is_global, TYPE);
            found.first()?;
            for it in found {
                let Target::Module(module) = &it.target else {
                    return None;
                };
                let is_open = |it: &Option<String>| world.is_open(it.as_deref(), module, &place);
                let scope = module.scope();
                let items = scope.items.iter().filter(|it| is_open(&it.visibility));
                names.extend(items.map(|it| it.name.clone()));
                for it in scope.uses.iter().filter(|it| is_open(&it.visibility)) {
                    names.insert(it.local.clone()?);
                }
            }
        }
        Some(names)
    }
}
