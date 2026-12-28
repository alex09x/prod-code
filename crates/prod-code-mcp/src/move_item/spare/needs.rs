/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The code that goes by an import: by its name, or by the functions of the trait that it brings.

use super::Import;
use super::lost::{Leads, Wanted, gone, leads, lost};
use crate::move_item::needs::{
    Functions, Member, Star, functions, functions_of_all, is_trait_at_most, names,
};
use crate::move_item::ownership::Owner;
use crate::move_item::rust_syntax::{Condition, are_apart, condition_of, unwrapped};
use crate::move_item::world::{Place, TYPE, Target, World, conditions, module_at};
use ra_ap_syntax::AstNode;
use std::path::PathBuf;

/// Code that needs an import.
#[derive(Clone, Debug)]
pub(in super::super) struct Need {
    pub file: PathBuf,
    pub module: Vec<String>,
    /// For which builds it is there, as far as the import does not say so itself.
    pub condition: Condition,
    /// It calls a function, and nothing but the name of that tells that it is one of the trait.
    pub is_call: bool,
    /// Nobody here knows the functions of the trait, or whether it is one.
    pub is_guess: bool,
    /// A macro gets the name. Only the compiler knows whether it does something with that.
    pub is_handed: bool,
}

impl Need {
    pub fn new(place: &Place, condition: Condition, is_call: bool) -> Self {
        Self {
            file: place.file.owner.file.clone(),
            module: place.module().to_vec(),
            condition,
            is_call,
            is_guess: false,
            is_handed: false,
        }
    }

    /// Whether every build has it that has the import.
    pub fn is_plain(&self) -> bool {
        self.condition == Condition::True
    }

    /// Whether the sources alone tell of it.
    pub fn is_sure(&self) -> bool {
        !(self.is_call || self.is_guess || self.is_handed)
    }

    pub fn is_for_tests(&self) -> bool {
        self.condition.implies(&Condition::Atom("test".to_string()))
    }
}

/// A trait that an import brings.
struct Trait {
    /// The name that the module has for it, and what it is.
    name: String,
    key: String,
    /// Its functions. `None` when nobody here knows them.
    functions: Option<Vec<String>>,
    /// The module of the import, when the call of a macro makes the trait.
    made_for: Option<Place>,
}

impl Trait {
    fn has(&self, function: &str) -> bool {
        let known = self.functions.as_ref();
        known.is_none_or(|it| it.iter().any(|it| it == function))
    }
}

impl Import<'_> {
    /// What it is compiled under.
    pub fn known(&self, world: &World) -> Option<Condition> {
        let mut all = world.conditions_of(&self.place(world)?);
        all.extend(conditions(&self.one.attributes).cloned());
        Some(condition_of(&all))
    }

    /// The code that has something by the import, which the first world has and the second one does
    /// not. The file of the import is `before` as it was before the move.
    pub fn needs(&self, with: &World, without: &World, before: &World) -> Vec<Need> {
        let Some(place) = self.place(with) else {
            return Vec::new();
        };
        let known = self.known(with).unwrap_or_default();
        let names = self.names(with);
        let traits = self.traits(with, &place, before);
        let macros = with.macros_with(place.krate(), |body| {
            let mut first = body.used.iter().map(|it| &it.parts[0]);
            first.any(|it| names.as_ref().is_none_or(|names| names.contains(it)))
                || body.members.iter().any(|it| {
                    traits
                        .iter()
                        .any(|one| one.functions.is_some() && one.has(&it.name))
                })
        });
        let macros = with.callers_too(place.krate(), macros);
        let wanted = Wanted {
            names: names.as_ref(),
            macros: &macros,
        };
        let mut all: Vec<Need> = Vec::new();
        for owner in self.owners(with) {
            all.extend(lost(owner, &wanted, (with, without)));
            if !traits.is_empty() {
                all.extend(calls(owner, (&traits, &wanted), (with, without)));
            }
        }
        all.retain(|it| !are_apart(&known, &it.condition));
        for it in &mut all {
            it.condition = match known.implies(&it.condition) {
                true => Condition::True,
                false => known.missing(&it.condition),
            };
        }
        all
    }

    /// The traits that it can bring to its module, which is at `place`.
    fn traits(&self, world: &World, place: &Place, before: &World) -> Vec<Trait> {
        let (mut found, mut others) = (Vec::new(), Vec::new());
        let mut add = |name: &str, target: &Target| {
            let functions = match target {
                Target::Item(..) => {
                    let members = target.item().map(|it| it.members.iter());
                    let names = members.into_iter().flatten().map(|(it, _)| it.clone());
                    Some(names.collect::<Vec<_>>())
                }
                Target::Other(path) => match functions(path) {
                    Functions::Known(list) => Some(list.map(String::from).collect()),
                    Functions::Unknown if self.can_be_trait(before, name) => None,
                    Functions::Unknown => return,
                    // `use std::convert::From;`
                    Functions::None => match functions_of_all(path) {
                        Some(list) => Some(list),
                        None => return,
                    },
                },
                _ => return,
            };
            if functions.as_ref().is_none_or(|it| !it.is_empty()) {
                found.push(Trait {
                    name: name.to_string(),
                    key: target.key(),
                    functions,
                    made_for: None,
                });
            }
        };
        let of = world.follow(place, &self.one.parts, self.one.is_global, TYPE);
        if world.can_be_made(place, self.one, &of) {
            let name = self.one.local.as_deref();
            let is_trait = name.is_none_or(|it| self.can_be_trait(before, it));
            return Vec::from_iter(is_trait.then(|| Trait {
                name: String::new(),
                key: String::new(),
                functions: None,
                made_for: Some(place.clone()),
            }));
        }
        for one in &of {
            match (&self.one.local, &one.target) {
                (Some(name), target) => add(name, target),
                (None, Target::Module(module)) => {
                    for name in world.traits_in(module, place) {
                        let parts =
                            [self.one.parts.as_slice(), std::slice::from_ref(&name)].concat();
                        let own = world.follow(place, &parts, self.one.is_global, TYPE);
                        own.iter().for_each(|it| add(&name, &it.target));
                    }
                    let beyond = world.functions_beyond(module, place);
                    if beyond.as_ref().is_none_or(|it| !it.is_empty()) {
                        others.push(Trait {
                            name: String::new(),
                            key: String::new(),
                            functions: beyond.map(|it| it.into_iter().collect()),
                            made_for: Some(place.clone()),
                        });
                    }
                }
                (None, _) => {}
            }
        }
        found.append(&mut others);
        found
    }

    /// Whether the code before the move had the name for a trait at most.
    fn can_be_trait(&self, before: &World, name: &str) -> bool {
        let places = self.places(before);
        places.iter().all(|it| is_trait_at_most(it, name))
    }
}

/// The calls in a file that have one of the traits in the first world, and not in the second one.
fn calls(
    owner: &Owner,
    (traits, wanted): (&[Trait], &Wanted),
    (with, without): (&World, &World),
) -> Vec<Need> {
    let mut found = Vec::new();
    let Some(file) = with.file(owner) else {
        return found;
    };
    let has_one = |it: &Trait| {
        let functions = it.functions.as_ref();
        functions.is_none_or(|it| it.iter().any(|it| file.text.contains(it.as_str())))
    };
    // `write!` calls `write_fmt`.
    let is_written = file.text.contains("write");
    if !(traits.iter().any(has_one) || is_written || wanted.is_in(&file.text)) {
        return found;
    }
    let view = unwrapped(&file.text, file.edition);
    let names = names(view.tree.syntax(), &|_| false);
    // The second world has the same modules, and an import less.
    let modules = |world: &World| world.top(owner).map_or(Vec::new(), |it| it.siblings());
    let (modules, after) = (modules(with), modules(without));
    let mut members = names.members.clone();
    // `two!(3)` calls what the macro does.
    let calls = names.used.iter().filter(|it| it.is_called(&names));
    for call in calls.filter(|it| wanted.is_written(it)) {
        let written = module_at(&modules, call.places[0]).map(|it| with.written_by(it, call));
        members.extend(written.into_iter().flatten().flat_map(|it| it.members));
    }
    for member in &members {
        let Some(place) = module_at(&modules, member.at) else {
            continue;
        };
        let mut own = with.conditions_of(place);
        own.extend(member.around.conditions.iter().cloned());
        own.extend(with.told(place.krate(), view.conditions_at(member.at)));
        let own = condition_of(&own);
        for one in traits.iter().filter(|it| it.has(&member.name)) {
            let ways =
                |world: &World, place: &Place| ways(world, place, (one, member), &names.stars);
            let left = after.get(place.index()).map(|it| ways(without, it));
            let gone = gone(&own, &ways(with, place), &left.unwrap_or_default());
            found.extend(gone.map(|it| Need {
                is_guess: one.functions.is_none(),
                ..Need::new(place, it, true)
            }));
        }
    }
    found
}

/// For which builds the code of `member` can call the functions of the trait.
fn ways(world: &World, place: &Place, (one, member): (&Trait, &Member), stars: &[Star]) -> Leads {
    if let Some(home) = &one.made_for {
        return made_ways(world, place, home);
    }
    let name = match one.name.as_str() {
        "_" => one.key.rsplit("::").next().unwrap_or_default(),
        name => name,
    };
    let mut found = world.traits_there(place, name, &one.key);
    for (parts, is_global) in &member.imports {
        found.extend(world.follow(place, parts, *is_global, TYPE));
    }
    for star in member.around.stars.iter().map(|it| &stars[*it]) {
        let parts = [star.parts.as_slice(), std::slice::from_ref(&one.name)].concat();
        found.extend(world.follow(place, &parts, star.is_global, TYPE));
    }
    found.retain(|it| it.target.key() == one.key);
    leads(found)
}

/// The same for one that a macro makes: in the module of its import, and where a star brings all of
/// that. The other world does not have the import.
fn made_ways(world: &World, place: &Place, home: &Place) -> Leads {
    let is_same = |it: &Place| {
        let same = it.scope().uses.len() == home.scope().uses.len();
        same && it.krate() == home.krate() && it.module() == home.module()
    };
    let mut stars = place.scope().uses.iter().filter(|it| it.local.is_none());
    let is_there = is_same(place)
        || stars.any(|star| {
            let found = world.follow(place, &star.parts, star.is_global, TYPE);
            let mut modules = found.iter().filter_map(|it| match &it.target {
                Target::Module(it) => Some(it),
                _ => None,
            });
            modules.any(is_same)
        });
    let all = is_there.then(|| (String::new(), Condition::True));
    all.into_iter().collect()
}
