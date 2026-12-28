/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The programs that compile one file, such as the tests around `tests/common/mod.rs`, and the places
//! where they can use what it declares.

pub(super) mod shared;

use super::callers::occurrences::{Wanted, occurrences};
use super::needs::{Around, names};
use super::ownership::{Graph, Owner};
use super::rust_syntax::{range, unwrapped};
use super::world::World;
use crate::signature::{offset_of, position_at};
use ra_ap_syntax::ast::{self, HasName};
use ra_ap_syntax::{AstNode, Edition, SyntaxKind, SyntaxNode};
use shared::{included_files, may_be_shared};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

type Place = (PathBuf, u32, u32);

/// Where a program can use the name.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Candidate {
    pub at: Place,
    /// The place to ask what it means, that of the trait for a function in its `impl`.
    pub ask: Place,
    /// The sources tell that it is a use.
    pub is_sure: bool,
}

/// One of the programs.
#[derive(Debug)]
pub(crate) struct Program {
    /// Its files, without those that others compile too.
    pub files: BTreeSet<PathBuf>,
    pub places: Vec<Candidate>,
}

#[derive(Debug, Default)]
pub(crate) struct Programs {
    pub all: Vec<Program>,
    /// Where the trait is that the name is a function of.
    pub of_trait: Option<Place>,
}

/// What the name at a place is.
enum What {
    /// An item, or a variant `of` an enum.
    Path {
        is_constant: bool,
        of: Option<String>,
    },
    /// A function or a constant of the type or trait with that name, which a trait has at this place.
    Member {
        of: String,
        of_trait: Option<usize>,
    },
    Field,
}

/// The programs that compile the file of `declared`, when there are several. That is where `name` is
/// declared.
pub(crate) fn programs(root: &Path, declared: &Place, name: &str) -> Programs {
    let (file, line, column) = declared;
    let Ok(text) = std::fs::read_to_string(file) else {
        return Programs::default();
    };
    let Some(at) = offset_of(&text, *line, *column) else {
        return Programs::default();
    };
    let Some(what) = what(&text, at) else {
        return Programs::default();
    };
    if !may_be_shared(root, file) {
        return Programs::default();
    }
    let Ok(graph) = Graph::load(root, file) else {
        return Programs::default();
    };
    let of = |file: &Path| -> BTreeSet<&str> {
        let nodes = graph.of_file(file);
        nodes.map(|it| it.identity.as_str()).collect()
    };
    let mut own = of(file);
    // `include!("../src/cli.rs")`
    let mut including = included_files(&graph);
    including.retain(|(_, included)| included == file);
    for (it, _) in &including {
        own.extend(of(it));
    }
    if own.len() < 2 {
        return Programs::default();
    }
    let world = World::new(&graph, BTreeMap::new(), &[]);
    let mut all = Vec::new();
    for krate in &own {
        let nodes = graph.nodes.iter();
        let nodes = nodes.filter(|it| it.identity == **krate && it.scope.start == 0);
        // An included file is a module of one program only, and yet others have it too.
        let is_own = |it: &Path| it != file && of(it).intersection(&own).count() == 1;
        let nodes: Vec<_> = nodes.filter(|it| is_own(&it.file)).collect();
        let mut places = Vec::new();
        for owner in &nodes {
            let Some(text) = graph.disk.text(&owner.file).filter(|it| it.contains(name)) else {
                continue;
            };
            let edition = owner.edition;
            let modules = world.top(owner).map_or(Vec::new(), |it| it.siblings());
            let (known, others) = match &what {
                What::Path { is_constant, of } => {
                    let name = match of {
                        Some(of) => format!("{of}::{name}"),
                        None => name.to_string(),
                    };
                    // One program can call the file `cli`, and another one `args`.
                    let homes = graph.of_file(file).filter(|it| it.identity == **krate);
                    let around = |it: &Owner| it.scope.start <= at && at <= it.scope.end;
                    let homes = homes.filter(|it| it.scope.start == 0 || around(it));
                    let homes: Vec<&Owner> = homes.collect();
                    let inner = homes.iter().map(|it| it.scope.start).max();
                    let homes = homes.iter().filter(|it| Some(it.scope.start) == inner);
                    let keys = homes.flat_map(|it| {
                        let module = it.module.segments.iter().map(|it| format!("::{it}"));
                        let path = format!("{krate} crate{}::{name}", module.collect::<String>());
                        // A module, and a macro that `#[macro_export]` puts into the root.
                        [format!("{path}::"), format!("{krate} crate::{name}!"), path]
                    });
                    let mut keys: BTreeSet<String> = keys.collect();
                    // No module has what stands in the included file, and the including one does.
                    if including.iter().any(|(it, _)| *it == owner.file) {
                        keys.insert(format!("::{name}"));
                    }
                    let wanted = Wanted {
                        name: self::last(&name),
                        is_constant: *is_constant,
                        functions: Vec::new(),
                        keys,
                    };
                    let (own, others) = occurrences(&world, (&text, &modules), &wanted);
                    (own.iter().map(|it| it.at).collect(), others)
                }
                _ => (BTreeSet::new(), BTreeSet::new()),
            };
            let place = |at: usize| {
                let (line, column) = position_at(&text, at).ok()?;
                Some((owner.file.clone(), line, column))
            };
            for (at, ask, is_active) in places_in(&text, edition, (name, &what)) {
                let is_sure = known.contains(&at);
                // The analyzer guesses in code that it does not compile.
                let is_plain = modules.first().is_none_or(|it| it.conditions().is_empty());
                if others.contains(&at) || !(is_sure || (is_active && is_plain)) {
                    continue;
                }
                places.extend(place(at).zip(place(ask)).map(|(at, ask)| Candidate {
                    at,
                    ask,
                    is_sure,
                }));
            }
        }
        places.sort_by_key(|it| !it.is_sure);
        all.push(Program {
            files: nodes.iter().map(|it| it.file.clone()).collect(),
            places,
        });
    }
    let of_trait = match what {
        What::Member { of_trait, .. } => of_trait.and_then(|at| position_at(&text, at).ok()),
        _ => None,
    };
    Programs {
        all,
        of_trait: of_trait.map(|(line, column)| (file.clone(), line, column)),
    }
}

/// `Red` of `Kind::Red`
fn last(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name)
}

/// What is declared at the place. `None` for something that no other file can name.
fn what(text: &str, at: usize) -> Option<What> {
    let tree = unwrapped(text, Edition::CURRENT).tree;
    let name = tree.syntax().descendants().filter_map(ast::Name::cast);
    let name = name
        .into_iter()
        .find(|it| range(it.syntax()).contains(&at))?;
    let node = name.syntax().parent()?;
    let list = node.parent()?;
    if ast::AssocItemList::can_cast(list.kind()) {
        let around = list.parent()?;
        if let Some(it) = ast::Trait::cast(around.clone()) {
            let own = it.name()?;
            return Some(What::Member {
                of: own.text().to_string(),
                of_trait: Some(range(own.syntax()).start),
            });
        }
        let implementation = ast::Impl::cast(around)?;
        let last = |it: ast::Type| -> Option<String> {
            let ast::Type::PathType(it) = it else {
                return None;
            };
            Some(it.path()?.segment()?.name_ref()?.text().to_string())
        };
        let of = implementation.trait_().or(implementation.self_ty());
        return Some(What::Member {
            of: of.and_then(last)?,
            of_trait: None,
        });
    }
    let is_constant = match node.kind() {
        SyntaxKind::RECORD_FIELD => return Some(What::Field),
        SyntaxKind::CONST | SyntaxKind::STATIC | SyntaxKind::STRUCT | SyntaxKind::VARIANT => true,
        _ if ast::Item::can_cast(node.kind()) => false,
        _ => return None,
    };
    let of = ast::Variant::cast(node).map(|it| it.parent_enum());
    let of = of.and_then(|it| it.name()).map(|it| it.text().to_string());
    Some(What::Path { is_constant, of })
}

/// The places of the name that can be a use of it, with those to ask, and whether every build has them.
fn places_in(
    text: &str,
    edition: Edition,
    (name, what): (&str, &What),
) -> Vec<(usize, usize, bool)> {
    let tree = unwrapped(text, edition).tree;
    let is_active = |around: &Around| around.conditions.iter().all(|it| it == "#[cfg(test)]");
    let is_constant = |it: &str| {
        let is_one = matches!(
            what,
            What::Path {
                is_constant: true,
                ..
            }
        );
        it == name && is_one
    };
    let found = names(tree.syntax(), &is_constant);
    let mut places: Vec<(usize, usize, bool)> = Vec::new();
    match what {
        What::Path { .. } => {
            for it in found.used.iter().chain(&found.by_import) {
                let parts = it.parts.iter().zip(&it.places).skip(it.imported);
                let parts = parts.filter(|(part, _)| *part == name);
                places.extend(parts.map(|(_, at)| (*at, *at, is_active(&it.around))));
            }
        }
        What::Member { of, of_trait } => {
            let own = found.members.iter().filter(|it| it.name == name);
            let own = own.map(|it| (it.at, it.at, is_active(&it.around)));
            let mut own: Vec<(usize, usize, bool)> = own.collect();
            // `Server::new` before all the `Vec::new`
            let is_near = |at: usize| {
                let path = text[..at].trim_end().strip_suffix("::");
                path.is_some_and(|it| it.trim_end().ends_with(of.as_str()))
            };
            own.sort_by_key(|(at, ..)| !is_near(*at));
            if of_trait.is_some() {
                places.extend(implementations(tree.syntax(), name));
            }
            places.extend(own);
        }
        What::Field => places.extend(fields(tree.syntax(), name)),
    }
    let mut seen = BTreeSet::new();
    places.retain(|(at, ..)| text[*at..].starts_with(name) && seen.insert(*at));
    places
}

/// `fn handle` in `impl Handler for Shop`, with the place of `Handler`.
fn implementations(tree: &SyntaxNode, name: &str) -> Vec<(usize, usize, bool)> {
    let all = tree.descendants().filter_map(ast::Impl::cast);
    let found = all.flat_map(|it| {
        let header = it.trait_().and_then(|it| {
            // It can stand there by another name, `use common::Handler as Hd;`.
            let ast::Type::PathType(it) = it else {
                return None;
            };
            let own = it.path()?.segment()?.name_ref()?;
            Some(range(own.syntax()).start)
        });
        let items = it.assoc_item_list().into_iter();
        let own = items.flat_map(|it| it.syntax().children().collect::<Vec<_>>());
        let own = own.filter_map(|it| it.children().find_map(ast::Name::cast));
        let own = own.filter(|it| it.text() == name);
        own.filter_map(|it| Some((range(it.syntax()).start, header?, true)))
            .collect::<Vec<_>>()
    });
    found.collect()
}

/// `shop.size`, `Shop { size: 1 }` and `Shop { size }`.
fn fields(tree: &SyntaxNode, name: &str) -> Vec<(usize, usize, bool)> {
    let names = tree.descendants_with_tokens();
    let names = names.filter_map(|it| it.into_token());
    let names = names.filter(|it| it.kind() == SyntaxKind::IDENT && it.text() == name);
    let found = names.filter(|it| {
        let mut around = it.parent_ancestors().skip(1);
        let in_tokens = it.prev_token().is_some_and(|it| it.text() == ".");
        let is_field = around.next().is_some_and(|it| match it.kind() {
            SyntaxKind::FIELD_EXPR
            | SyntaxKind::RECORD_EXPR_FIELD
            | SyntaxKind::RECORD_PAT_FIELD => true,
            // `Shop { size }`
            SyntaxKind::PATH_SEGMENT | SyntaxKind::IDENT_PAT => {
                let mut above = it.ancestors().skip(1).take(3);
                above.any(|it| {
                    matches!(
                        it.kind(),
                        SyntaxKind::RECORD_EXPR_FIELD | SyntaxKind::RECORD_PAT_FIELD
                    )
                })
            }
            _ => false,
        });
        is_field || in_tokens
    });
    found
        .map(|it| usize::from(it.text_range().start()))
        .map(|at| (at, at, true))
        .collect()
}
