/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The traits that an item needs only for their methods. Nothing in its code names them.

use super::std_traits::{Functions, functions, is_std};
use super::ways::Way;
use super::{Around, Member, Moving, Needs, Role, Wanted, common, names, negated};
use crate::move_item::rust_syntax::{condition_of, exclude, range, unwrapped};
use crate::move_item::world::{By, Found, Named, Place, TYPE, Target, conditions};
use ra_ap_syntax::{AstNode, ast};

/// How a trait has to do with the methods that the item calls.
#[derive(Clone, Copy, PartialEq)]
enum Brings {
    One,
    None,
    /// It is of another crate, or no trait at all.
    Unknown,
}

/// What the trait has to do with the `methods`, and where the item uses it, if somebody knows.
fn brings<'a>(found: &Found, methods: &'a [Member]) -> (Brings, Vec<&'a Around>) {
    let of = |is_one: &dyn Fn(&str) -> bool| {
        let own = methods.iter().filter(|it| is_one(&it.name));
        own.map(|it| &it.around).collect::<Vec<_>>()
    };
    let told = |around: Vec<&'a Around>| match around.is_empty() {
        true => (Brings::None, around),
        false => (Brings::One, around),
    };
    match &found.target {
        Target::Item(..) => {
            let members = found.target.item().map(|it| &it.members);
            told(of(&|name| {
                members.is_some_and(|it| it.iter().any(|(it, _)| it == name))
            }))
        }
        Target::Variant(..) | Target::Module(_) => (Brings::None, Vec::new()),
        Target::Other(path) => match functions(path) {
            Functions::Known(list) => {
                let list: Vec<&str> = list.collect();
                told(of(&|name| list.contains(&name)))
            }
            Functions::Unknown => (Brings::Unknown, of(&|_| true)),
            Functions::None => (Brings::None, Vec::new()),
        },
    }
}

impl Moving<'_> {
    /// Adds the imports of the traits whose `methods` the item calls. Those that can be such a trait go
    /// to `traits`, for the compiler to say.
    pub(super) fn traits(&self, methods: &[Member], needs: &mut Needs) {
        if methods.is_empty() {
            return;
        }
        let scope = self.old.scope();
        for (index, import) in scope.uses.iter().enumerate() {
            let is_named = needs.imports.iter().any(|it| it.from == Some(index));
            if is_named {
                continue;
            }
            let of = self
                .world
                .follow(self.old, &import.parts, import.is_global, TYPE);
            if self.world.can_be_made(self.old, import, &of) {
                self.unknown_trait((index, methods), needs);
            }
            for mut one in of {
                one.by = match import.local {
                    Some(_) => By::Import(index),
                    None => By::Star(index),
                };
                one.conditions
                    .extend(conditions(&import.attributes).cloned());
                match (&one.target, &import.local) {
                    // The traits of a module that the star shows.
                    (Target::Module(module), None) => {
                        for name in self.world.traits_in(module, self.old) {
                            let found = self.world.lookup(self.old, &name, TYPE);
                            for one in found.iter().filter(|it| it.by == By::Star(index)) {
                                self.one_trait(&name, one, (index, methods), needs);
                            }
                        }
                        // `use crate::prelude::*;` with a `pub use std::io::prelude::*;` there
                        let beyond = self.world.functions_beyond(module, self.old);
                        let is_met = |it: &&Member| match &beyond {
                            Some(all) => all.contains(&it.name),
                            None => true,
                        };
                        let own: Vec<Member> = methods.iter().filter(is_met).cloned().collect();
                        if !own.is_empty() {
                            self.unknown_trait((index, &own), needs);
                        }
                    }
                    (Target::Other(path), None) => {
                        let path = path.trim_start_matches("::");
                        let conditions = self.wanted_under(&one, &[]);
                        let own = (import.parts.as_slice(), path);
                        if self.has_star(own, import.is_global, &conditions) {
                            continue;
                        }
                        needs.traits.push(Wanted {
                            name: None,
                            path: format!("{path}::*"),
                            conditions,
                            from: Some(index),
                        });
                    }
                    (_, None) => {}
                    (_, Some(local)) => self.one_trait(local, &one, (index, methods), needs),
                }
            }
        }
        // A trait that the old module declares itself.
        let is_other = |it: &&Named| !it.members.is_empty() && it.span != self.item.span;
        for item in scope.items.iter().filter(is_other) {
            let found = self.world.lookup(self.old, &item.name, TYPE);
            for one in found.iter().filter(|it| it.by == By::Own) {
                self.one_trait(&item.name, one, (usize::MAX, methods), needs);
            }
        }
    }

    /// Adds the import with that index, which can bring a trait that the call of a macro makes.
    fn unknown_trait(&self, (index, methods): (usize, &[Member]), needs: &mut Needs) {
        let import = &self.old.scope().uses[index];
        let path = super::ways::absolute(self, &import.parts);
        let path = path.unwrap_or_else(|| import.parts.join("::"));
        let start = if import.is_global { "::" } else { "" };
        let path = match import.local.as_deref() {
            None => format!("{start}{path}::*"),
            Some(name) if import.parts.last().is_some_and(|it| it != name) => {
                format!("{start}{path} as {name}")
            }
            Some(_) => format!("{start}{path}"),
        };
        if import.local.is_none()
            && self.has_star(
                (&import.parts, &path[..path.len() - 3]),
                import.is_global,
                &[],
            )
        {
            return;
        }
        let around = common(methods.iter().map(|it| &it.around));
        let own = conditions(&import.attributes).chain(&around);
        let wanted = Wanted {
            name: import.local.clone(),
            path,
            conditions: self.wanted(own),
            from: Some(index),
        };
        // The compiler says whether the code of this build needs it, and not that of others.
        let is_unseen = wanted.conditions.iter().any(|it| it != "#[cfg(test)]");
        let name = import.local.as_deref();
        let is_trait = name.is_none_or(|name| is_trait_at_most(self.old, name));
        match is_unseen && is_trait && self.is_met(index, methods) {
            true => {
                needs.by_method.push(import.parts.join("::"));
                needs.imports.push(wanted);
            }
            false => needs.traits.push(wanted),
        }
    }

    fn one_trait(
        &self,
        name: &str,
        one: &Found,
        (index, methods): (usize, &[Member]),
        needs: &mut Needs,
    ) {
        let (brings, around) = brings(one, methods);
        let key = one.target.key();
        let own = if name == "_" {
            key.rsplit("::").next().unwrap_or(&key)
        } else {
            name
        };
        // One that stands under `#[cfg(..)]` as a whole is needed there alone.
        let mut conditions = self.wanted_under(one, &common(around));
        let there = self.world.traits_there(self.new, own, &key);
        let mut is_there = there.iter().filter(|it| {
            let mut own = it.conditions.iter();
            own.all(|it| conditions.contains(it))
        });
        let is_there = brings == Brings::None || is_there.next().is_some();
        // `OsStrExt` for `unix` and that for `windows` are two traits.
        let is_wanted = |it: &Wanted| {
            let is_same = it.name.as_deref() == Some(name) && name != "_";
            is_same && !exclude(&it.conditions, &conditions)
        };
        // The old file can be done with it all the same.
        if let Some(import) = self.old.scope().uses.get(index)
            && brings == Brings::One
        {
            needs.by_method.push(import.parts.join("::"));
        }
        if is_there || needs.imports.iter().any(is_wanted) {
            return;
        }
        let (Way::Path(path), closed) = self.way(own, one) else {
            return;
        };
        if brings == Brings::One {
            needs.closed.extend(closed);
        }
        // It is there for some builds, and this import is for the others.
        for it in there.iter().flat_map(|it| &it.conditions) {
            let others = negated(it).filter(|it| !conditions.contains(it));
            conditions.extend(others);
        }
        // `Write` of `std::fmt` can be there beside this one of `std::io`.
        let there = self.world.lookup(self.new, name, TYPE);
        let is_taken = there.iter().any(|it| it.target.key() != key);
        let path = match name == "_" || is_taken {
            true => format!("{} as _", path.split(" as ").next().unwrap_or(&path)),
            false => path,
        };
        let name = if is_taken { "_" } else { name };
        let wanted = Wanted {
            name: Some(name.to_string()),
            path,
            conditions,
            from: Some(index).filter(|it| *it < usize::MAX && !is_taken),
        };
        // A by-value receiver can win over an autoref without any compiler error.
        // Even a subsequently removed import can change what the moved call means.
        if brings == Brings::One
            && let Some(function) = self.met_there(one, methods)
        {
            needs.problems.push(format!(
                "importing `{own}` into {} could change which `{function}` method is called. \
                 Qualify the call with its trait before moving the item",
                self.called.1
            ));
        }
        // A trait of another crate comes along at once. The compiler says when no method is of it, and
        // it does not see the code for other builds.
        let scope = self.old.scope();
        let import = wanted.from.map(|it| &scope.uses[it]);
        let is_trait = brings == Brings::One
            || wanted.from.is_some_and(|index| {
                let name = scope.uses[index].local.as_deref();
                let name = name.filter(|_| !is_std(&key) && self.is_met(index, methods));
                name.is_some_and(|name| is_trait_at_most(self.old, name))
            });
        if !is_trait {
            needs.traits.push(wanted);
            return;
        }
        let paths = import.map(|it| it.parts.join("::"));
        let own = wanted.path.split(" as ").next().map(String::from);
        needs.by_method.extend(paths.into_iter().chain(own));
        needs.imports.push(wanted);
    }
}

impl Moving<'_> {
    /// A function of a trait of the checkout that the code of the new module calls, of another one as
    /// it does not have this.
    fn met_there(&self, one: &Found, methods: &[Member]) -> Option<String> {
        let item = one.target.item()?;
        // A different trait can already supply the method even if the destination
        // has no call to it yet.
        for other in &self.new.scope().items {
            if other.members.is_empty() {
                continue;
            }
            for member in methods {
                if item.members.iter().any(|(name, _)| *name == member.name)
                    && other.members.iter().any(|(name, _)| *name == member.name)
                {
                    return Some(member.name.clone());
                }
            }
        }
        let file = &self.new.file;
        let tree = unwrapped(&file.text, file.edition).tree;
        let there = names(tree.syntax(), &|_| false).members;
        let mut there = there.iter().filter(|it| {
            let is_near = self.new.scope().span.contains(&it.at);
            is_near && item.members.iter().any(|(name, _)| *name == it.name)
        });
        there.next().map(|it| it.name.clone())
    }

    /// Whether one of the `methods` can be of the import with that index. Code that is there without
    /// the feature of an import does not need it, unless there is another one for the rest.
    fn is_met(&self, index: usize, methods: &[Member]) -> bool {
        let uses = &self.old.scope().uses;
        let own: Vec<String> = conditions(&uses[index].attributes).cloned().collect();
        let mut twins = uses.iter().enumerate();
        if own.is_empty() || twins.any(|(at, it)| at != index && it.local == uses[index].local) {
            return true;
        }
        let around = self.world.conditions_of(self.old);
        let of_item = conditions(&self.item.attributes).chain(&around);
        let of_item: Vec<String> = of_item.cloned().collect();
        let own = condition_of(&own);
        methods.iter().any(|it| {
            let all = [of_item.as_slice(), &it.around.conditions].concat();
            condition_of(&all).implies(&own)
        })
    }
}

/// Whether the code in the file of `place` has the name for a trait, as in `T: Name`, or nowhere. An
/// import without any use is one for the methods.
pub(in crate::move_item) fn is_trait_at_most(place: &Place, name: &str) -> bool {
    let file = &place.file;
    let tree = unwrapped(&file.text, file.edition).tree;
    let is_bound = |at: usize| {
        let names = tree.syntax().descendants().filter_map(ast::NameRef::cast);
        let mut names = names.filter(|it| range(it.syntax()).start == at);
        let path = names.find_map(|it| it.syntax().ancestors().nth(2));
        let of = path
            .and_then(|it| it.parent())
            .filter(|it| ast::PathType::can_cast(it.kind()));
        let around = of.as_ref().and_then(|it| it.parent());
        around.is_some_and(|around| match ast::Impl::cast(around.clone()) {
            Some(it) => it.trait_().map(|it| it.syntax().clone()) == of,
            None => ast::TypeBound::can_cast(around.kind()),
        })
    };
    let used = names(tree.syntax(), &|_| false).used;
    let mut others = used
        .iter()
        .filter(|it| it.role != Role::Import && it.parts[0] == name);
    others.all(|it| it.parts.len() == 1 && is_bound(it.places[0]))
}
