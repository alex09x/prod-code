/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What macros such as `cfg_net!` say about the items that they get: `#[cfg(feature = "net")]`.

use super::{Graph, Owner};
use crate::move_item::rust_syntax::{
    Condition, are_apart, condition_of, is_known, macro_of, unwrapped,
};
use crate::move_item::world::{Body, Scope, attributes, conditions};
use ra_ap_syntax::AstNode;
use ra_ap_syntax::ast::{self, HasName};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, PoisonError};

/// What a macro does that hands on each item as it gets it.
#[derive(Clone, Debug)]
pub(crate) struct Handing {
    /// `#[cfg(feature = "net")]` for each of them. `None` when no line can say it.
    pub conditions: Option<Vec<String>>,
    /// `#[doc(hidden)]` and the like, which it writes in front of them as well.
    pub dress: Vec<String>,
}

/// One of the macros of a name, with the conditions of its own.
struct Macro {
    own: Condition,
    body: Body,
    is_exported: bool,
}

impl Graph {
    /// What the macro does that has the `condition` `cfg_net!` for its items in a crate. `None` for one
    /// that the checkout does not have, or that makes something else of them.
    pub(crate) fn handing(&self, krate: &str, condition: &str) -> Option<Arc<Handing>> {
        let name = macro_of(condition).trim_end_matches('!').to_string();
        let key = (krate.to_string(), name);
        let known = || self.said.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = known().get(&key) {
            return known.clone();
        }
        let found = self.handed(&key.0, &key.1).map(Arc::new);
        known().insert(key, found.clone());
        found
    }

    fn handed(&self, krate: &str, name: &str) -> Option<Handing> {
        let mut all = self.macros_called((krate, true), name);
        if all.is_empty() {
            all = self.macros_called((krate, false), name);
            all.retain(|it| it.is_exported);
        }
        if all.is_empty() || !all.iter().all(|it| it.body.is_whole) {
            return None;
        }
        let of = |it: &Macro| match it.body.is_empty {
            true => Some(Condition::False),
            false => it.body.given.as_ref().map(|it| condition_of(it)),
        };
        // Two for the same builds that say something else are for different modules.
        let is_one = all.iter().enumerate().all(|(at, one)| {
            let mut others = all[at + 1..].iter();
            others.all(|it| are_apart(&one.own, &it.own) || of(one) == of(it))
        });
        let each = all.iter().map(|it| Some(it.own.and(&of(it)?)));
        let each: Option<Vec<Condition>> = each.collect();
        let whole = each.filter(|_| is_one).map(|all| {
            let all = all.into_iter();
            all.fold(Condition::False, |all, it| all.or(&it))
        });
        let conditions = whole.filter(Condition::is_plain).map(|it| match it {
            Condition::True => Vec::new(),
            it => vec![format!("#[cfg({it})]")],
        });
        Some(Handing {
            conditions,
            dress: all.swap_remove(0).body.dress,
        })
    }

    /// The macros of the name in the crate, or in the others.
    fn macros_called(&self, (krate, is_own): (&str, bool), name: &str) -> Vec<Macro> {
        let mut seen: BTreeSet<&PathBuf> = BTreeSet::new();
        let nodes = self.nodes.iter().filter(|it| it.scope.start == 0);
        let nodes = nodes.filter(|it| (it.identity == krate) == is_own);
        let mut found = Vec::new();
        for owner in nodes.filter(|it| seen.insert(&it.file)) {
            let text = self.disk.text(&owner.file).unwrap_or_default();
            if !text.contains("macro_rules!") || !text.contains(name) {
                continue;
            }
            let tree = unwrapped(&text, owner.edition).tree;
            let rules = tree
                .syntax()
                .descendants()
                .filter_map(ast::MacroRules::cast);
            let rules = rules.filter(|it| it.name().is_some_and(|it| it.text() == name));
            found.extend(rules.map(|it| {
                let own = attributes(&it);
                Macro {
                    own: condition_of(&conditions(&own).cloned().collect::<Vec<_>>()),
                    body: Body::new(&it),
                    is_exported: own.iter().any(|it| it.contains("macro_export")),
                }
            }));
        }
        found
    }

    /// The `conditions` in a crate with what such macros say in the place of these.
    pub(crate) fn told(&self, krate: &str, conditions: Vec<String>) -> Vec<String> {
        if conditions.iter().all(|it| is_known(it)) {
            return conditions;
        }
        let all = conditions.into_iter().flat_map(|it| match is_known(&it) {
            true => vec![it],
            false => {
                let own = self.handing(krate, &it);
                let own = own.and_then(|it| it.conditions.clone());
                own.unwrap_or(vec![it])
            }
        });
        all.collect()
    }

    /// The same for all that a file has in its modules.
    pub(in crate::move_item) fn tell(&self, krate: &str, scopes: &mut [Scope]) {
        let tell = |all: &mut Vec<String>| {
            if !all.iter().all(|it| is_known(it)) {
                *all = self.told(krate, std::mem::take(all));
            }
        };
        for scope in scopes {
            tell(&mut scope.conditions);
            scope
                .uses
                .iter_mut()
                .for_each(|it| tell(&mut it.attributes));
            scope
                .items
                .iter_mut()
                .for_each(|it| tell(&mut it.attributes));
            scope.words.values_mut().for_each(tell);
            scope
                .calls
                .iter_mut()
                .for_each(|it| tell(&mut it.conditions));
        }
    }

    /// The same for the conditions of the modules.
    pub fn with_macros(self) -> Self {
        if self.nodes.iter().all(|it| it.condition.is_plain()) {
            return self;
        }
        let told = |owner: &Owner| {
            let mut parts = BTreeSet::new();
            owner.condition.atoms(&mut parts);
            let parts = parts.into_iter().map(|it| (format!("#[cfg({it})]"), it));
            let unknown = parts.filter(|(it, _)| !is_known(it));
            unknown.fold(owner.condition.clone(), |all, (it, part)| {
                let own = self.handing(&owner.identity, &it);
                let own = own.and_then(|it| it.conditions.clone());
                own.map_or(all.clone(), |it| all.with(&part, &condition_of(&it)))
            })
        };
        let mut nodes = self.nodes.clone();
        for it in &mut nodes {
            it.condition = told(it);
        }
        Self::of(nodes, self.disk)
    }

    /// What the code at the place `at` in the `text` of a crate is there for by the macros around it.
    pub fn said_at(&self, owner: &Owner, (text, at): (&str, usize)) -> Condition {
        let around = unwrapped(text, owner.edition).conditions_at(at);
        condition_of(&self.told(&owner.identity, around))
    }
}
