/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What the item has of the types that stay in the old file: private fields and functions.

use super::meant::{Meant, sources};
use super::{Fields, plain, stays};
use crate::move_item::execute::{Job, Written};
use crate::move_item::needs::{Role, names, tokens};
use crate::move_item::rust_syntax::{item_at, parse};
use crate::move_item::world::{Found, Place, TYPE, Target, VALUE, World};
use ra_ap_syntax::SyntaxKind::IDENT;
use ra_ap_syntax::ast;
use ra_ap_syntax::{AstNode, SyntaxNode, SyntaxToken, T};
use std::collections::BTreeSet;

/// Opens what the item has of the types that stay in the old file, as the sources tell it: `Shelf(1)`
/// and `Shelf::check(..)`, and `self.items` for a method. The analyzer tells what it has of other
/// values, and nobody knows that for the code of other builds.
pub(in crate::move_item) fn known(job: &Job, meant: Meant, written: &mut Written) {
    let before = job.plan.before();
    let mut wanted = stays::Wanted::default();
    wanted.members.known = meant.functions;
    for (of, fields) in meant.fields {
        wanted.add(of, Some(fields));
    }
    wanted.members.guessed = meant.unknown_functions;
    for source in sources(job, &before) {
        // An item is looked at as it stands in its new place.
        let item = job.plan.later.is_none();
        let item = item.then(|| parse(&written.item, job.edition).syntax().clone());
        let tree = item.unwrap_or(source.node);
        of_code(
            job,
            &before,
            (&source.old, &tree),
            &meant.unknown_fields,
            &mut wanted,
        );
    }
    stays::open(job, written, &wanted);
}

/// What the code at `tree` has of such types, which was in the module `old`. It has the `fields` of
/// something that nobody knows.
fn of_code(
    job: &Job,
    before: &World,
    (old, tree): (&Place, &SyntaxNode),
    fields: &BTreeSet<String>,
    wanted: &mut stays::Wanted,
) {
    let is_unseen = !fields.is_empty() || !wanted.members.guessed.is_empty();
    let words = tokens(tree);
    let names = words.windows(2).filter(|it| {
        let is_name = matches!(it[0].kind(), IDENT);
        is_name && (is_unseen || matches!(it[1].kind(), T!['('] | T!['{'] | T![::] | T![:]))
    });
    let names: BTreeSet<&str> = names.map(|it| it[0].text()).collect();
    // `self.inner.size` has a type that only the declaration of `inner` names.
    let mut inner: Vec<Vec<String>> = Vec::new();
    // `super::Shelf`
    let by_path = by_path(before, old, tree);
    if !fields.is_empty() {
        let mut next: Vec<(Place, String)> =
            names.iter().map(|it| (old.clone(), plain(it))).collect();
        next.push((old.clone(), type_name(job).unwrap_or_default()));
        next.extend(
            by_path
                .iter()
                .map(|(place, name)| (place.clone(), name.clone())),
        );
        for _ in 0..MOST_STEPS {
            let found = next
                .iter()
                .flat_map(|(place, name)| before.lookup(place, name, TYPE));
            let found: Vec<Found> = found.collect();
            next.clear();
            for it in &found {
                let (Some(of), Target::Item(place, index)) = (path_of(&it.target), &it.target)
                else {
                    continue;
                };
                if inner.contains(&of) {
                    continue;
                }
                inner.push(of);
                let text = &place.file.text[place.scope().items[*index].span.clone()];
                let words = text.split(|it: char| !it.is_alphanumeric() && it != '_');
                let words = words.filter(|it| it.starts_with(char::is_uppercase));
                next.extend(words.map(|it| (place.clone(), it.to_string())));
            }
        }
    }
    for of in inner {
        wanted.can_use(of, fields.clone());
    }
    let types = names.iter().filter(|it| plain(it) != job.name);
    let types: Vec<&str> = types.copied().collect();
    let mut add = |of: Vec<String>, uses: Uses| {
        if !uses.members.is_empty() {
            wanted.members.of.insert(of.clone(), uses.members);
        }
        if uses.has_all || !uses.fields.is_empty() {
            wanted.add(of, (!uses.has_all).then_some(uses.fields));
        }
    };
    for name in types {
        for it in before.lookup(old, &plain(name), TYPE) {
            if let Some(of) = path_of(&it.target) {
                add(of, uses(tree, &[name]));
            }
        }
    }
    for (place, name) in &by_path {
        for it in before.lookup(place, name, TYPE) {
            if let Some(of) = path_of(&it.target) {
                add(of, uses(tree, &[name.as_str()]));
            }
        }
    }
    // `.map(Id)` has all fields, as `Id(1)` does.
    let values = self::names(tree, &|_| false).used;
    let values = values
        .iter()
        .filter(|it| it.parts.len() == 1 && it.kinds == VALUE);
    for used in values.filter(|it| it.role == Role::Plain) {
        for it in before.lookup(old, &used.parts[0], VALUE) {
            let item = it.target.item().filter(|it| it.kinds & TYPE != 0);
            if let Some(of) = item.and_then(|_| path_of(&it.target)) {
                let has_all = true;
                add(
                    of,
                    Uses {
                        has_all,
                        ..Uses::default()
                    },
                );
            }
        }
    }
    if job.plan.later.is_some() {
        for it in tree.descendants().filter_map(ast::Impl::cast) {
            if let Some(of) = type_of(before, old, &it) {
                add(of, uses(it.syntax(), &["Self", "self"]));
            }
        }
        return;
    }
    let node = item_at(job.source, job.line, Some(&job.name), job.edition);
    let around = node.and_then(|it| it.ancestors().find_map(ast::Impl::cast));
    if let Some(of) = around.and_then(|it| type_of(before, old, &it)) {
        add(of, uses(tree, &["Self", "self"]));
    }
}

/// How far the types of fields are followed: `self.inner.buf.size`.
const MOST_STEPS: usize = 3;

/// The types that the code names by a path, with the modules that declare them.
fn by_path(before: &World, old: &Place, tree: &SyntaxNode) -> Vec<(Place, String)> {
    let mut found: Vec<(Place, String)> = Vec::new();
    let modules = old.siblings();
    for used in names(tree, &|_| false).used {
        let at = crate::move_item::world::module_at(&modules, used.places[0]);
        let place = at.filter(|_| old.index() == 0).unwrap_or(old);
        for end in 2..=used.parts.len() {
            let parts = &used.parts[..end];
            for it in before.follow_in_code(place, parts, used.is_global, TYPE) {
                let Target::Item(home, index) = &it.target else {
                    continue;
                };
                let name = &home.scope().items[*index].name;
                if !found.iter().any(|(one, it)| one.is(home) && it == name) {
                    found.push((home.clone(), name.clone()));
                }
            }
        }
    }
    found
}

/// The name of the type whose `impl` has the item.
fn type_name(job: &Job) -> Option<String> {
    let node = item_at(job.source, job.line, Some(&job.name), job.edition)?;
    let around = node.ancestors().find_map(ast::Impl::cast)?;
    let ast::Type::PathType(it) = around.self_ty()? else {
        return None;
    };
    Some(plain(it.path()?.segment()?.name_ref()?.text()))
}

/// The path of a type of the checkout.
fn path_of(target: &Target) -> Option<Vec<String>> {
    match target {
        Target::Item(place, index) if !place.scope().items[*index].is_module => {
            let name = place.scope().items[*index].name.clone();
            Some([place.module(), &[name]].concat())
        }
        _ => None,
    }
}

/// The path of the type that the `impl` is for.
fn type_of(world: &World, place: &Place, of: &ast::Impl) -> Option<Vec<String>> {
    let ast::Type::PathType(it) = of.self_ty()? else {
        return None;
    };
    let (parts, is_global) = crate::move_item::world::parts(&it.path()?);
    let found = world.follow_in_code(place, &parts, is_global, TYPE);
    found.iter().find_map(|it| path_of(&it.target))
}

#[derive(Debug, Default)]
struct Uses {
    fields: Fields,
    members: BTreeSet<String>,
    /// `Self { size, ..other }` and `Self(1, 2)` have all fields.
    has_all: bool,
}

/// Where the name behind `Shelf::` or `Shelf::<u8>::` is. `at` is behind `Shelf`.
fn behind(words: &[SyntaxToken], mut at: usize) -> Option<usize> {
    let kind = |at: usize| words.get(at).map(|it| it.kind());
    loop {
        // `::` is one token in code and two in what a macro gets.
        at += match (kind(at)?, kind(at + 1)) {
            (T![::], _) => 1,
            (T![:], Some(T![:])) => 2,
            _ => return None,
        };
        if kind(at)? != T![<] {
            return Some(at);
        }
        let mut depth = 0;
        loop {
            match kind(at)? {
                T![<] => depth += 1,
                T![>] => depth -= 1,
                _ => {}
            }
            at += 1;
            if depth == 0 {
                break;
            }
        }
    }
}

/// What the item has of a type that it calls so. `self` is a value of it.
fn uses(tree: &SyntaxNode, own: &[&str]) -> Uses {
    let mut uses = Uses::default();
    let words = tokens(tree);
    let kind = |at: usize| words.get(at).map(|it| it.kind());
    for (at, word) in words.iter().enumerate() {
        match (word.text(), kind(at + 1)) {
            ("self", Some(T![.])) if own.contains(&"self") => {
                let Some(name) = words.get(at + 2) else { break };
                // `self.0.size` has `0.size` or `0.1` as one number.
                let name = plain(name.text().split('.').next().unwrap_or_default());
                match kind(at + 3) {
                    Some(T!['('] | T![::] | T![:]) => uses.members.insert(name),
                    _ => uses.fields.insert(name),
                };
            }
            (of, next) if of != "self" && own.contains(&of) => {
                uses.has_all |= next == Some(T!['(']);
                let name = behind(&words, at + 1).and_then(|it| words.get(it));
                uses.members.extend(name.map(|it| plain(it.text())));
            }
            _ => {}
        }
    }
    let is_own = |it: Option<ast::Path>| {
        let name = it.and_then(|it| it.segment()?.name_ref());
        name.is_some_and(|it| own.iter().any(|one| *one == it.text()))
    };
    for node in tree.descendants() {
        let of = |is: fn(SyntaxNode) -> Option<Option<ast::Path>>| node.ancestors().find_map(is);
        let path = match node.kind() {
            it if ast::RecordExprField::can_cast(it) => {
                of(|it| ast::RecordExpr::cast(it).map(|it| it.path()))
            }
            it if ast::RecordPatField::can_cast(it) => {
                of(|it| ast::RecordPat::cast(it).map(|it| it.path()))
            }
            it if ast::RecordExpr::can_cast(it) => {
                let one = ast::RecordExpr::cast(node.clone());
                let list = one.as_ref().and_then(|it| it.record_expr_field_list());
                let has_base = list.is_some_and(|it| it.spread().is_some());
                uses.has_all |= has_base && is_own(one.and_then(|it| it.path()));
                continue;
            }
            _ => continue,
        };
        let first = node.first_token().map(|it| plain(it.text()));
        uses.fields.extend(first.filter(|_| is_own(path.flatten())));
    }
    uses
}

#[cfg(test)]
mod tests {
    use super::*;
    use ra_ap_syntax::Edition;

    #[test]
    fn a_method_tells_what_it_has_of_its_type() {
        let item = "pub fn all(&self, other: &Shelf) -> Self {\n    self.items.len(); self.0.x; \
                    other.seen; self.check(1); self.of::<u8>(); Self::new(); Shelf::<u8>::made(); Other::none();\n    \
                    let Self { count, r#type: t } = self; f!(self.told, self.asked(), Self::MOST);\n    \
                    Self { size: 1, name }\n}\n";
        let uses = |item: &str, own: &[&str]| uses(parse(item, Edition::CURRENT).syntax(), own);
        let own = uses(item, &["Self", "self"]);
        let told = |all: &BTreeSet<String>| all.iter().cloned().collect::<Vec<_>>().join(" ");
        assert_eq!(told(&own.fields), "0 count items name size told type");
        assert_eq!(told(&own.members), "MOST asked check new of");
        assert!(!own.has_all);
        let other = uses(item, &["Shelf"]);
        assert_eq!(
            (told(&other.fields), told(&other.members)),
            (String::new(), "made".to_string())
        );
        for item in ["Self { size: 1, ..self }", "Self(1, 2)", "f!(Shelf(1, 2))"] {
            let item = format!("fn all(self) -> Self {{ {item} }}");
            assert!(uses(&item, &["Self", "Shelf"]).has_all, "{item}");
        }
    }
}
