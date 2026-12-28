/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! For which builds a module is there, and who can name it.

use super::scopes::{Named, TYPE, Use, conditions};
use super::{Found, Place, Target, World};
use crate::move_item::needs::functions_in;
use crate::move_item::ownership::{Owner, normalize};
use crate::move_item::rust_syntax::{Condition, condition_of};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;

impl World<'_> {
    /// The conditions under which the module at `place` is there: its own and those of all around it.
    pub fn conditions_of(&self, place: &Place) -> Vec<String> {
        let mut found = place.conditions().to_vec();
        let mut owner = place.file.owner.clone();
        if let Some((above, conditions)) = self.added_under(&owner) {
            found.extend(conditions);
            found.extend(self.conditions_of(&above));
        }
        while let Some((above, conditions)) = self.declared_under(&owner) {
            found.extend(conditions);
            owner = above;
        }
        let mut seen = BTreeSet::new();
        found.retain(|it| seen.insert(it.clone()));
        found
    }

    /// The module that gets the `mod x;` of a new one, with the conditions there.
    fn added_under(&self, owner: &Owner) -> Option<(Place, Vec<String>)> {
        let mut added = self.added.iter();
        let added = added.find(|it| {
            let one = &it.owner;
            one.file == owner.file && one.identity == owner.identity && one.module == owner.module
        })?;
        let (_, above) = owner.module.segments.split_last()?;
        let above = self.places(&owner.identity, above).into_iter().next()?;
        Some((above, added.conditions.clone()))
    }

    /// The file that declares the module of `owner`, with the conditions there.
    fn declared_under(&self, owner: &Owner) -> Option<(Owner, Vec<String>)> {
        let (file, declaration) = owner.declaration.as_ref()?;
        let mut nodes = self.graph.of_file(file).filter(|it| it.scope.start == 0);
        let above = nodes.find(|it| it.identity == owner.identity)?;
        let above = above.clone();
        let source = self.file(&above)?;
        let (name, module) = owner.module.segments.split_last()?;
        let mut scopes = source.scopes.iter().filter(|it| it.module == module);
        let found = scopes.find_map(|scope| {
            let same = scope.items.iter();
            // `mod sys { .. }` for the other builds has no file.
            let has_file = |it: &&Named| source.text[it.span.clone()].ends_with(';');
            let same = same.filter(|it| it.is_module && it.name == *name && has_file(it));
            let same: Vec<_> = same.collect();
            let has_path = |it: &&&Named| it.attributes.iter().any(|it| it.contains("path"));
            let mut all: Vec<String> = match same.len() > 1 && !same.iter().any(|it| has_path(&it))
            {
                // One file is there for all of them.
                true => {
                    let each = same.iter().map(|it| {
                        let own: Vec<String> = conditions(&it.attributes).cloned().collect();
                        condition_of(&own)
                    });
                    match each.fold(Condition::False, |all, it| all.or(&it)) {
                        Condition::True => Vec::new(),
                        any => vec![format!("#[cfg({any})]")],
                    }
                }
                // One name can have a file for each kind of build.
                false => {
                    let own = same.iter().find(|it| it.span.end == declaration.span.end);
                    let item = own.or(same.first().filter(|_| same.len() == 1))?;
                    conditions(&item.attributes).cloned().collect()
                }
            };
            all.extend(scope.conditions.iter().cloned());
            Some(all)
        });
        Some((above, found.unwrap_or_default()))
    }

    /// The module on the way to that of `owner` which code in `from` cannot name, with the file that
    /// declares it.
    pub fn closed_to(&self, owner: &Owner, from: &Place) -> Option<(String, PathBuf)> {
        let path = &owner.module.segments;
        (0..path.len()).find_map(|end| {
            let above = self.places(&owner.identity, &path[..end]);
            above.iter().find_map(|place| {
                let mut items = place.scope().items.iter();
                let item = items.find(|it| it.is_module && it.name == path[end]);
                // One that the move makes is not declared yet.
                let mut added = self.added.iter();
                let added = added.find(|it| it.owner.module.segments == path[..=end]);
                let visibility = match item {
                    Some(item) => &item.visibility,
                    None => &added?.visibility,
                };
                let is_open = self.is_open(visibility.as_deref(), place, from);
                (!is_open).then(|| (path[end].clone(), place.file.owner.file.clone()))
            })
        })
    }

    /// The modules of the crate that others can name, by their paths from it on.
    pub fn open_modules(&self, krate: &str) -> Rc<BTreeSet<Vec<String>>> {
        if let Some(known) = self.open.borrow().get(krate) {
            return known.clone();
        }
        let open = Rc::new(self.find_open_modules(krate));
        let mut known = self.open.borrow_mut();
        known.insert(krate.to_string(), open.clone());
        open
    }

    fn find_open_modules(&self, krate: &str) -> BTreeSet<Vec<String>> {
        let roots = self.places(krate, &[]);
        let mut open: BTreeSet<Vec<String>> = BTreeSet::from([Vec::new()]);
        // What a star shows is open, and the module of the star by that alone is not.
        let mut shown = BTreeSet::new();
        let mut next: Vec<Place> = roots;
        while let Some(place) = next.pop() {
            if !shown.insert((place.file.owner.file.clone(), place.module().to_vec())) {
                continue;
            }
            let scope = place.scope();
            let modules = scope.items.iter().filter(|it| it.is_module);
            for it in modules.filter(|it| it.visibility.as_deref() == Some("pub")) {
                let below = [place.module(), std::slice::from_ref(&it.name)].concat();
                next.extend(self.places(krate, &below));
                open.insert(below);
            }
            let added = self.added.iter().filter(|it| {
                let module = it.owner.module.segments.split_last();
                it.owner.identity == krate
                    && it.visibility.as_deref() == Some("pub")
                    && module.is_some_and(|(_, above)| above == place.module())
            });
            for it in added {
                next.extend(self.places(krate, &it.owner.module.segments));
                open.insert(it.owner.module.segments.clone());
            }
            for it in scope.uses.iter().filter(|it| it.is_public()) {
                let found = self.follow(&place, &it.parts, it.is_global, TYPE);
                for one in found {
                    let Target::Module(module) = one.target else {
                        continue;
                    };
                    if module.krate() != krate {
                        continue;
                    }
                    if it.local.is_some() {
                        open.insert(module.module().to_vec());
                    }
                    next.push(module);
                }
            }
        }
        open
    }

    /// The names of what can be a trait among those that a star on `module` brings to `from`.
    pub fn traits_in(&self, module: &Place, from: &Place) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        let (mut seen, mut next) = (Vec::<Place>::new(), vec![module.clone()]);
        while let Some(place) = next.pop() {
            if seen.iter().any(|it| it.is(&place)) {
                continue;
            }
            let scope = place.scope();
            let own = scope.items.iter().filter(|it| !it.members.is_empty());
            names.extend(own.map(|it| it.name.clone()));
            let uses = scope.uses.iter();
            for one in uses.filter(|it| self.is_open(it.visibility.as_deref(), &place, from)) {
                for found in self.follow(&place, &one.parts, one.is_global, TYPE) {
                    let is_trait = match &found.target {
                        Target::Other(_) => true,
                        target => target.item().is_some_and(|it| !it.members.is_empty()),
                    };
                    match (&one.local, found.target) {
                        (Some(name), _) if is_trait => drop(names.insert(name.clone())),
                        (None, Target::Module(module)) => next.push(module),
                        _ => {}
                    }
                }
            }
            seen.push(place);
        }
        names
    }

    /// The functions of traits that a star on `module` can bring to `from` and that no item there has:
    /// those of another crate, or of what a macro makes. `None` stands for any.
    pub fn functions_beyond(&self, module: &Place, from: &Place) -> Option<BTreeSet<String>> {
        let mut all = BTreeSet::new();
        let (mut seen, mut next) = (Vec::<Place>::new(), vec![module.clone()]);
        while let Some(place) = next.pop() {
            if seen.iter().any(|it| it.is(&place)) {
                continue;
            }
            let scope = place.scope();
            // `make!(Next, next_one);` can write the trait with that function.
            for call in &scope.calls {
                let path = (call.parts.as_slice(), call.is_global);
                if self.can_write_traits(&place, path) {
                    all.extend(scope.words.keys().cloned());
                }
            }
            let stars = scope.uses.iter().filter(|it| it.local.is_none());
            for one in stars.filter(|it| self.is_open(it.visibility.as_deref(), &place, from)) {
                for found in self.follow(&place, &one.parts, one.is_global, TYPE) {
                    match found.target {
                        Target::Other(path) => all.extend(functions_in(&path)?),
                        Target::Module(module) => next.push(module),
                        _ => {}
                    }
                }
            }
            seen.push(place);
        }
        Some(all)
    }

    /// Whether an import in the module at `place`, which leads to what is `found`, can bring a trait that
    /// the call of a macro makes.
    pub fn can_be_made(&self, place: &Place, import: &Use, found: &[Found]) -> bool {
        let is_unknown = |module: &Place, it: &Use| {
            let leads = self.follow(module, &it.parts, it.is_global, u8::MAX);
            leads.is_empty()
        };
        if import.local.is_some() {
            return found.is_empty() && is_unknown(place, import);
        }
        found.iter().any(|it| match &it.target {
            Target::Module(module) => module.scope().uses.iter().any(|it| {
                let is_shown = || self.is_open(it.visibility.as_deref(), module, place);
                it.local.is_some() && is_shown() && is_unknown(module, it)
            }),
            _ => false,
        })
    }

    /// The module that has `name` from the call of a macro, among that at `place` and those whose names
    /// it has by a star, and the conditions of that call. Nobody can be sure of it:
    /// `tags! { TEXT = 1 }`.
    pub fn made_in(&self, place: &Place, name: &str) -> Option<(Place, Vec<String>)> {
        let (mut seen, mut next) = (Vec::<Place>::new(), vec![place.clone()]);
        while let Some(module) = next.pop() {
            if seen.iter().any(|it| it.is(&module)) {
                continue;
            }
            let scope = module.scope();
            if let Some(when) = scope.words.get(name).cloned() {
                return Some((module, when));
            }
            if let Some(when) = self.made_by_call(&module, name) {
                return Some((module, when));
            }
            if self.takes_in(&module, name) {
                return Some((module, Vec::new()));
            }
            let stars = scope.uses.iter().filter(|it| it.local.is_none());
            for it in stars.filter(|it| self.is_open(it.visibility.as_deref(), &module, place)) {
                let found = self.follow(&module, &it.parts, it.is_global, TYPE);
                next.extend(found.into_iter().filter_map(|it| match it.target {
                    Target::Module(module) => Some(module),
                    _ => None,
                }));
            }
            seen.push(module);
        }
        None
    }

    /// Whether a file that the module takes in with `include!` has the word.
    fn takes_in(&self, place: &Place, word: &str) -> bool {
        let folder = place.file.owner.file.parent();
        let mut files = place.scope().included.iter();
        files.any(|it| {
            let file = folder.map(|folder| normalize(&folder.join(it)));
            let text = file.and_then(|it| self.graph.disk.text(&it));
            let is_letter = |c: char| c.is_alphanumeric() || c == '_';
            text.is_some_and(|it| it.split(|c: char| !is_letter(c)).any(|it| it == word))
        })
    }

    /// Whether the star can bring names that nobody here knows: those of another crate, or of what a
    /// macro makes.
    pub fn can_have_more(&self, place: &Place, star: &Use) -> bool {
        if star.local.is_some() {
            return false;
        }
        let (mut seen, mut next) = (Vec::<Place>::new(), vec![(place.clone(), star.clone())]);
        while let Some((at, star)) = next.pop() {
            let found = self.follow(&at, &star.parts, star.is_global, TYPE);
            if found.is_empty() || found.iter().any(|it| matches!(it.target, Target::Other(_))) {
                return true;
            }
            for it in found {
                let Target::Module(module) = it.target else {
                    continue;
                };
                if seen.iter().any(|it| it.is(&module)) {
                    continue;
                }
                let uses = module.scope().uses.iter();
                let uses = uses.filter(|it| it.local.is_none());
                let uses = uses.filter(|it| self.is_open(it.visibility.as_deref(), &module, place));
                next.extend(uses.map(|it| (module.clone(), it.clone())));
                seen.push(module);
            }
        }
        false
    }

    /// Whether the module has the name for something else too, which is there in other builds than the
    /// item: `#[cfg(unix)] fn open` and `#[cfg(windows)] fn open`.
    pub fn has_other(&self, owner: &Owner, name: &str, kinds: u8) -> bool {
        let places = self.places(&owner.identity, &owner.module.segments);
        let mut own = places.iter().filter(|it| it.file.owner.file == owner.file);
        own.any(|place| {
            let items = place.scope().items.iter();
            let same = items.filter(|it| it.name == name && it.kinds & kinds != 0);
            let same: Vec<&Named> = same.collect();
            // `mod imp;` can stand there once for each of two features, and is one module.
            let has_file = |it: &&&Named| place.file.text[it.span.clone()].ends_with(';');
            let is_one = same.iter().filter(has_file).all(|it| it.is_module)
                && same.iter().filter(has_file).count() == same.len()
                && {
                    let below = [place.module(), &[name.to_string()]].concat();
                    let all = self.places(place.krate(), &below).into_iter();
                    let files = all.map(|it| it.file.owner.file.clone());
                    files.collect::<BTreeSet<PathBuf>>().len() == 1
                };
            // `pub(crate) use five;` is the macro itself.
            let is_itself = |it: &Use| it.parts.len() == 1 && it.parts[0] == name;
            // `pub use pending::pending;` brings a function, and nothing for the module `pending`.
            let is_apart = |it: &Use| {
                let leads = |kinds: u8| self.follow(place, &it.parts, it.is_global, kinds);
                leads(kinds).is_empty() && !leads(u8::MAX).is_empty()
            };
            let uses = place.scope().uses.iter();
            let mut uses = uses.filter(|it| it.local.as_deref() == Some(name) && !is_itself(it));
            (same.len() > 1 && !is_one) || uses.any(|it| !is_apart(it))
        })
    }

    /// Whether the module has another file for other builds.
    pub fn has_twin(&self, owner: &Owner) -> bool {
        self.nodes().any(|it| {
            it.identity == owner.identity && it.module == owner.module && it.file != owner.file
        })
    }
}
