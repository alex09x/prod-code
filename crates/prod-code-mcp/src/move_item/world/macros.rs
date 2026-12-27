/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a macro of the checkout writes. The names there are those of whoever calls it: `HashMap` in
//! `macro_rules! map { () => { HashMap::new() } }`.

use super::inside::declared;
use super::{File, Found, Leaf, MACRO, Place, Target, World, leaves};
use crate::move_item::needs::{
    Around, Member, Names, Role, Used, conditional, imports, names_in_rules, tokens,
};
use crate::move_item::rust_syntax::{Condition, condition_of, parse, range, unwrapped};
use ra_ap_syntax::{AstNode, Edition, SyntaxToken, ast};
use std::collections::{BTreeMap, BTreeSet};

/// The code that a macro writes where it is called.
pub(in crate::move_item) struct InMacro {
    /// Its names, each at the place of the call.
    pub used: Vec<Used>,
    pub members: Vec<Member>,
    /// The fields that it reads.
    pub fields: BTreeSet<String>,
}

/// How deep macros are looked into that call each other.
const MOST_DEPTH: usize = 3;

/// What a macro of `macro_rules!` writes.
pub(super) struct Body {
    names: Names,
    /// Its imports for the module that calls it, and whether `$crate` stands in front.
    uses: Vec<(Leaf, bool)>,
    /// The names of the items that it always makes.
    items: Vec<(String, u8)>,
    /// The conditions of all places where it writes what it gets. `None` when they differ.
    given: Option<Vec<String>>,
    /// It writes nothing of that: `macro_rules! debug { ($($it:tt)*) => {} }`.
    is_empty: bool,
}

impl Body {
    fn new(rules: &ast::MacroRules) -> Self {
        let whole = rules.token_tree().into_iter();
        let parts = whole.flat_map(|it| it.syntax().children().collect::<Vec<_>>());
        let parts: Vec<_> = parts.filter_map(ast::TokenTree::cast).collect();
        let written: Vec<_> = parts.iter().skip(1).step_by(2).collect();
        // `$( use a::*; )*` is no block, and `mod tests { use super::*; }` has its own names.
        let is_near = |all: &ast::TokenTree, at: usize| {
            let mut inner = all.syntax().descendants().skip(1);
            !inner.any(|it| {
                let before = it.prev_sibling_or_token();
                let is_repeated = before.is_some_and(|it| it.to_string() == "$");
                range(&it).contains(&at) && !is_repeated
            })
        };
        let uses = written.iter().flat_map(|it| {
            let own = imports(it.syntax()).into_iter();
            let own = own.filter(|(at, _)| is_near(it, *at));
            own.flat_map(|(_, statement)| read(&statement))
        });
        let items = written.iter().flat_map(|it| declared(&tokens(it.syntax())));
        let variables = |all: &[SyntaxToken]| -> Vec<usize> {
            let is_variable = |at: &usize| {
                let name = all.get(at + 1).map_or("", |it| it.text());
                all[*at].text() == "$" && name != "crate" && name.starts_with(char::is_alphabetic)
            };
            (0..all.len()).filter(is_variable).collect()
        };
        let mut each = written.iter().map(|it| variables(&tokens(it.syntax())));
        let is_empty = each.all(|it| it.is_empty());
        let given = written.iter().map(|it| {
            let all = tokens(it.syntax());
            let conditional = conditional(&all);
            let places = variables(&all).into_iter();
            let each = places.map(|at| {
                let own = conditional.iter().filter(|(span, _)| span.contains(&at));
                own.flat_map(|(_, it)| it.clone()).collect::<Vec<_>>()
            });
            let each: Vec<Vec<String>> = each.collect();
            let first = each.first().cloned().unwrap_or_default();
            let is_one = each.iter().all(|it| *it == first);
            (is_one && !(first.is_empty() && !conditional.is_empty())).then_some(first)
        });
        let given: Vec<Option<Vec<String>>> = given.collect();
        let is_one = given.windows(2).all(|it| it[0] == it[1]);
        let is_same = is_one && !rules.syntax().text().to_string().contains("cfg!");
        let given = given.into_iter().next().flatten().filter(|_| is_same);
        Self {
            given,
            is_empty,
            names: names_in_rules(rules),
            uses: uses.collect(),
            items: items.collect(),
        }
    }
}

/// The parts of `use $crate::a::{one, two};`.
fn read(statement: &str) -> Vec<(Leaf, bool)> {
    let plain = statement.replace("$crate", "crate");
    let is_of_macro = plain != statement;
    if plain.contains('$') {
        return Vec::new();
    }
    let tree = parse(&plain, Edition::CURRENT);
    let mut uses = tree.syntax().children().filter_map(ast::Use::cast);
    let tree = uses.next().and_then(|it| it.use_tree());
    let all = tree.map_or(Vec::new(), |it| leaves(&it));
    all.into_iter().map(|it| (it, is_of_macro)).collect()
}

impl File {
    fn bodies(&self) -> &BTreeMap<usize, Body> {
        self.bodies.get_or_init(|| {
            if !self.text.contains("macro_rules!") {
                return BTreeMap::new();
            }
            let tree = unwrapped(&self.text, self.edition).tree;
            let all = tree
                .syntax()
                .descendants()
                .filter_map(ast::MacroRules::cast);
            all.map(|it| (range(it.syntax()).end, Body::new(&it)))
                .collect()
        })
    }
}

impl World<'_> {
    /// The code that the macros write which the code of `names` calls in the module at `place`.
    pub fn in_macros(&self, place: &Place, names: &Names) -> Vec<InMacro> {
        let calls = names.used.iter().chain(&names.by_import);
        let calls = calls.filter(|it| it.is_called(names));
        calls.flat_map(|it| self.written_by(place, it)).collect()
    }

    /// The same for the macro of one `call`.
    pub fn written_by(&self, place: &Place, call: &Used) -> Vec<InMacro> {
        let mut found = Vec::new();
        self.written(place, call, (call, 0), &mut found);
        found
    }

    /// The macros of a crate in whose code something `is_wanted`.
    pub fn macros_with(&self, krate: &str, is_wanted: impl Fn(&Names) -> bool) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let nodes = self.nodes().filter(|it| it.scope.start == 0);
        for owner in nodes.filter(|it| it.identity == krate) {
            let text = self.text(&owner.file);
            if !text.is_some_and(|it| it.contains("macro_rules!")) {
                continue;
            }
            let Some(file) = self.file(owner) else {
                continue;
            };
            let items = file.scopes.iter().flat_map(|it| &it.items);
            let own = items.filter(|it| {
                let body = file.bodies().get(&it.span.end);
                it.kinds == MACRO && body.is_some_and(|it| is_wanted(&it.names))
            });
            found.extend(own.map(|it| it.name.clone()));
        }
        found
    }

    /// The imports that the macro of a `call` writes into the module at `place`, each with the place in
    /// whose crate `$crate` leads.
    pub(super) fn uses_by<'t>(
        &self,
        found: &'t [Found],
    ) -> impl Iterator<Item = (Leaf, Option<Place>)> + 't {
        found.iter().flat_map(|it| {
            let Target::Item(home, index) = &it.target else {
                return Vec::new();
            };
            let end = home.scope().items[*index].span.end;
            let body = home.file.bodies().get(&end);
            let uses = body.iter().flat_map(|it| &it.uses);
            let uses =
                uses.map(|(leaf, is_of_macro)| (leaf.clone(), is_of_macro.then(|| home.clone())));
            uses.collect::<Vec<_>>()
        })
    }

    /// Whether the macro of the path can write a trait. Nobody here knows that of another crate.
    pub(super) fn can_write_traits(&self, place: &Place, path: (&[String], bool)) -> bool {
        let found = self.follow_in_code(place, path.0, path.1, MACRO);
        found.iter().any(|it| match &it.target {
            Target::Item(home, index) => {
                let span = home.scope().items[*index].span.clone();
                home.file.text[span].contains("trait ")
            }
            _ => true,
        })
    }

    /// For which builds the macro of the path writes what it gets, where all of that is known. One for
    /// some builds can drop it, and that for the others not.
    pub fn given_to(&self, place: &Place, path: (&[String], bool)) -> Option<Condition> {
        let found = self.follow_in_code(place, path.0, path.1, MACRO);
        let each = found.iter().map(|it| match &it.target {
            Target::Item(home, index) => {
                let end = home.scope().items[*index].span.end;
                let body = home.file.bodies().get(&end)?;
                let own = condition_of(&it.conditions);
                Some(match body.is_empty {
                    true => Condition::False,
                    false => own.and(&condition_of(body.given.as_ref()?)),
                })
            }
            _ => None,
        });
        let each: Option<Vec<Condition>> = each.collect();
        let mut each = each?.into_iter();
        let first = each.next()?;
        Some(each.fold(first, |all, it| all.or(&it)))
    }

    /// The conditions of the call in the module at `place` whose macro always makes an item `name`.
    pub(super) fn made_by_call(&self, place: &Place, name: &str) -> Option<Vec<String>> {
        place.scope().calls.iter().find_map(|call| {
            let path = (call.parts.as_slice(), call.is_global);
            let found = self.follow_in_code(place, path.0, path.1, MACRO);
            let mut bodies = found.iter().filter_map(|it| match &it.target {
                Target::Item(home, index) => {
                    let end = home.scope().items[*index].span.end;
                    home.file.bodies().get(&end)
                }
                _ => None,
            });
            let is_it = bodies.any(|it| it.items.iter().any(|(it, _)| it == name));
            is_it.then(|| call.conditions.clone())
        })
    }

    fn written(
        &self,
        place: &Place,
        call: &Used,
        (outer, depth): (&Used, usize),
        found: &mut Vec<InMacro>,
    ) {
        let targets = match call.parts.as_slice() {
            [name] if !call.is_global => self.lookup(place, name, MACRO),
            parts => self.follow_in_code(place, parts, call.is_global, MACRO),
        };
        for Found { target, .. } in targets {
            let Target::Item(home, _) = &target else {
                continue;
            };
            let end = target.item().map(|it| it.span.end);
            let Some(body) = end.and_then(|it| home.file.bodies().get(&it)) else {
                continue;
            };
            let body = &body.names;
            let at = outer.places[0];
            let used = body.used.iter().filter(|it| !it.is_called(body));
            let around = |inner: &Around| {
                let mut around = outer.around.clone();
                around.conditions.extend(inner.conditions.iter().cloned());
                around
            };
            let used = used.map(|it| Used {
                places: vec![at; it.parts.len()],
                around: around(&it.around),
                depth: outer.depth,
                role: match it.is_named(&home.file.text) {
                    true => Role::Plain,
                    false => it.role,
                },
                ..it.clone()
            });
            let members = body.members.iter().map(|it| Member {
                at,
                around: around(&it.around),
                ..it.clone()
            });
            found.push(InMacro {
                used: used.collect(),
                members: members.collect(),
                fields: body.fields.clone(),
            });
            // One macro calls another one, which its own module knows.
            let inner = body.used.iter().filter(|it| it.is_called(body));
            for it in inner.filter(|_| depth < MOST_DEPTH) {
                self.written(home, it, (outer, depth + 1), found);
            }
        }
    }
}
