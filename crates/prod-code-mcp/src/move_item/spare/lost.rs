/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What code would lose without an import.

use super::needs::Need;
use crate::move_item::needs::{Role, Used, names, paths, tokens};
use crate::move_item::ownership::Owner;
use crate::move_item::rust_syntax::{Condition, condition_of, exclude, unwrapped};
use crate::move_item::world::{Found, Place, VALUE, World, module_at, parts};
use ra_ap_syntax::{AstNode, SyntaxNode, SyntaxToken, ast};
use std::collections::{BTreeMap, BTreeSet};

/// The names that an import brings, or all, and the macros that write one of them where they are
/// called.
pub(super) struct Wanted<'w> {
    pub names: Option<&'w BTreeSet<String>>,
    pub macros: &'w BTreeSet<String>,
}

impl Wanted<'_> {
    /// Whether a file can have one of them.
    pub fn is_in(&self, text: &str) -> bool {
        let of = |all: &BTreeSet<String>| all.iter().any(|it| text.contains(it.as_str()));
        self.names.is_none_or(of) || of(self.macros)
    }

    fn has(&self, name: &str) -> bool {
        self.names.is_none_or(|it| it.contains(name))
    }

    /// Whether the code calls one of the macros.
    pub fn is_written(&self, call: &Used) -> bool {
        let name = call.parts.last();
        name.is_some_and(|it| self.macros.contains(it))
    }
}

/// For which builds a name leads to each thing.
pub(super) type Leads = BTreeMap<String, Condition>;

pub(super) fn leads(found: impl IntoIterator<Item = Found>) -> Leads {
    let mut all = Leads::new();
    for it in found {
        let when = condition_of(&it.conditions);
        let own = all.entry(it.target.key()).or_insert(Condition::False);
        *own = own.or(&when);
    }
    all
}

/// The builds of the code under `own` that had something and no longer have it.
pub(super) fn gone(own: &Condition, known: &Leads, left: &Leads) -> Option<Condition> {
    let mut all: Option<Condition> = None;
    for (key, when) in known {
        let when = own.and(when);
        let left = left.get(key).cloned().unwrap_or(Condition::False);
        if when.implies(&left) {
            continue;
        }
        let gone = when.and(&left.not());
        all = Some(all.map_or(gone.clone(), |it| it.or(&gone)));
    }
    all.filter(|it| *it != Condition::False)
}

/// The paths of a file that do not lead as far in the second world as in the first one.
pub(super) fn lost(owner: &Owner, wanted: &Wanted, (with, without): (&World, &World)) -> Vec<Need> {
    let mut lost = Vec::new();
    if !with.text(&owner.file).is_some_and(|it| wanted.is_in(&it)) {
        return lost;
    }
    let Some(file) = with.file(owner) else {
        return lost;
    };
    let view = unwrapped(&file.text, file.edition);
    let tree = &view.tree;
    // The second world has the same modules, and an import less.
    let modules = with.top(owner).map_or(Vec::new(), |it| it.siblings());
    let after = without.top(owner).map_or(Vec::new(), |it| it.siblings());
    // `let names = ..;` is a variable, however many functions have the name.
    let is_constant = |name: &str| {
        let mut found = modules.iter().flat_map(|it| with.lookup(it, name, VALUE));
        wanted.has(name)
            && (name.starts_with(char::is_uppercase) || found.any(|it| it.target.is_constant()))
    };
    let code = self::names(tree.syntax(), &is_constant);
    // What a macro writes has the names of the code that calls it.
    let calls = code.used.iter().filter(|it| it.is_called(&code));
    let written = calls.filter(|it| wanted.is_written(it)).flat_map(|call| {
        let Some(module) = module_at(&modules, call.places[0]) else {
            return Vec::new();
        };
        let found = with.written_by(module, call).into_iter();
        let found = found.flat_map(|it| it.used);
        let inner = with.inner_calls(module, call).into_iter().map(|it| Used {
            role: Role::Plain,
            ..it
        });
        found.chain(inner).collect()
    });
    let written: Vec<Used> = written.collect();
    let all = code.used.iter().cloned().chain(in_rules(tree.syntax()));
    for it in all.chain(written) {
        if !it.parts.iter().any(|it| wanted.has(it)) {
            continue;
        }
        let Some(module) = module_at(&modules, it.places[0]) else {
            continue;
        };
        let kinds = if it.parts.len() == 1 {
            it.kinds
        } else {
            u8::MAX
        };
        let leads = |world: &World, place: Option<&Place>| -> Leads {
            let found = place.map(|place| match it.role {
                Role::Import => world.follow(place, &it.parts, it.is_global, kinds),
                _ => world.follow_in_code(place, &it.parts, it.is_global, kinds),
            });
            // `#[cfg(unix)] use sys::open;` is no way to the one for the others.
            let own = &it.around.conditions;
            let found = found.unwrap_or_default().into_iter();
            leads(found.filter(|it| !exclude(own, &it.conditions)))
        };
        let mut own = with.conditions_of(module);
        own.extend(it.around.conditions.iter().cloned());
        own.extend(with.told(module.krate(), view.conditions_at(it.places[0])));
        let given = (it.role == Role::Tokens).then(|| {
            let at = (it.places[0] as u32).into();
            given(
                (with, module),
                tree.syntax().token_at_offset(at).right_biased(),
            )
        });
        let given = given.flatten();
        let mut own = condition_of(&own);
        if let Some(given) = &given {
            own = own.and(given);
        }
        let known = leads(with, Some(module));
        // Nobody here knows what it is, and the import brings it: `TEXT` of `tags! { TEXT = 1 }`.
        let is_unknown = known.is_empty() && !matches!(it.role, Role::Import | Role::Tokens);
        let is_unknown = is_unknown && wanted.names.is_some_and(|all| all.contains(&it.parts[0]));
        let gone = match is_unknown {
            true => Some(own),
            false => gone(&own, &known, &leads(without, after.get(module.index()))),
        };
        let is_handed = given.is_some();
        lost.extend(gone.map(|it| Need {
            is_handed,
            ..Need::new(module, it, false)
        }));
    }
    lost
}

/// For which builds the macro that gets the token uses it, when that is known.
fn given((world, module): (&World, &Place), token: Option<SyntaxToken>) -> Option<Condition> {
    let calls = token.into_iter().flat_map(|it| it.parent_ancestors());
    let call = calls.filter_map(ast::MacroCall::cast).last()?;
    let (parts, is_global) = parts(&call.path()?);
    world.given_to(module, (&parts, is_global))
}

/// The paths from `$crate` on in the macros of a file, which can be used in any build.
fn in_rules(tree: &SyntaxNode) -> Vec<Used> {
    let all = tree.descendants().filter_map(ast::MacroRules::cast);
    let lists = all.filter_map(|it| it.token_tree());
    let found = lists.flat_map(|it| {
        let paths = paths(&tokens(it.syntax())).into_iter();
        paths.filter(|it| it.is_of_macro).map(|it| Used {
            parts: it.parts,
            is_global: false,
            places: it.places,
            kinds: u8::MAX,
            last: u8::MAX,
            role: Role::Plain,
            depth: 0,
            imported: 0,
            around: Default::default(),
        })
    });
    found.collect()
}

/// Whether the modules of the crate that others can name show them the `names` in the second world as
/// in the first one, whatever the build.
pub(super) fn shows_all(
    krate: &str,
    names: Option<&BTreeSet<String>>,
    with: &World,
    without: &World,
) -> bool {
    let is_library = with
        .nodes()
        .any(|it| it.identity == krate && it.kind == "lib");
    if !is_library {
        return true;
    }
    let Some(names) = names else {
        return false;
    };
    with.open_modules(krate).iter().all(|module| {
        names.iter().all(|name| {
            let shown = |world: &World| -> BTreeSet<String> {
                let places = world.places(krate, module).into_iter();
                let found = places.flat_map(|it| world.shown(&it, name));
                found.map(|it| it.target.key()).collect()
            };
            shown(with).is_subset(&shown(without))
        })
    })
}
