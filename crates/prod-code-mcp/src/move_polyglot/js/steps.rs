/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a file does while it loads, one statement after the other, and what its functions need when
//! something calls them.

use std::collections::{BTreeMap, BTreeSet};

use oxc_ast::AstKind;
use oxc_ast::ast::{Expression, MethodDefinitionKind, Statement};
use oxc_semantic::{NodeId, SymbolId};
use oxc_span::GetSpan;

use super::item::starts_at;
use super::moments::{Moment, Walker};
use super::read::{Source, names_of, range};

/// How likely it is that code runs while its file loads.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd, Eq, Ord)]
pub(super) enum Chance {
    /// `app.get("/", () => take)` keeps the function for later.
    Small,
    /// `create(() => take)` can make its result of it.
    Good,
    Sure,
}

/// Whether code calls what it names.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Call {
    No,
    /// It hands it to a function, which can call it at once or later.
    Maybe(Chance),
    Yes,
}

/// A name that code needs when it runs.
#[derive(Clone, Debug)]
pub(super) struct Need {
    pub name: String,
    /// `take` in `a.take`.
    pub part: Option<String>,
    pub at: usize,
    pub call: Call,
    /// Less than sure in a function that another one gets.
    pub chance: Chance,
}

/// One statement at the top of a file.
pub(super) struct Step {
    pub at: usize,
    /// The names that have a value after it. Those of functions have one from the start.
    pub binds: Vec<String>,
    pub needs: Vec<Need>,
}

#[derive(Default)]
pub(super) struct Steps {
    pub steps: Vec<Step>,
    /// What runs when `take()`, `new Shop()`, `Shop.make()` or `loader.load()` is called.
    pub bodies: BTreeMap<String, Vec<Need>>,
}

impl Steps {
    /// The first statement that needs `name`, itself or by a function of the file that it calls.
    pub fn first_use(&self, name: &str) -> Option<usize> {
        let mut steps = self.steps.iter();
        steps.position(|it| self.lead_to(&it.needs, name, &mut BTreeSet::new()))
    }

    fn lead_to(&self, needs: &[Need], name: &str, seen: &mut BTreeSet<String>) -> bool {
        needs.iter().any(|it| {
            let part = it.part.iter().map(|it| format!(".{it}"));
            let body = format!("{}{}", it.name, part.collect::<String>());
            it.name == name
                || (it.call != Call::No && seen.insert(body.clone()) && {
                    let inside = self.bodies.get(&body);
                    inside.is_some_and(|it| self.lead_to(it, name, seen))
                })
        })
    }
}

/// Where the value of `symbol` is used. A type is gone when the code runs, and a list of exports
/// hands on the name alone.
pub(super) fn values<'s>(
    source: &'s Source,
    symbol: SymbolId,
) -> impl Iterator<Item = NodeId> + 's {
    let nodes = source.semantic.nodes();
    let references = source.semantic.scoping().get_resolved_references(symbol);
    let references = references.filter(|it| it.is_value());
    let ids = references.map(|it| it.node_id());
    ids.filter(move |id| is_run(nodes.parent_kind(*id)))
}

/// Whether what stands in `parent` is there when the code runs.
fn is_run(parent: AstKind) -> bool {
    !matches!(
        parent,
        AstKind::ExportSpecifier(_) | AstKind::TSTypeQuery(_)
    )
}

/// The steps of a file. With `has_metadata` the compiler writes the types into the code that a class
/// with decorators has in its declarations.
pub(super) fn steps(source: &Source, has_metadata: bool) -> Steps {
    let (scoping, nodes) = (source.semantic.scoping(), source.semantic.nodes());
    let body = &source.program.body;
    let is_default = |it: &Statement| matches!(it, Statement::ExportDefaultDeclaration(_));
    let steps = body.iter().map(|it| Step {
        at: starts_at(it),
        binds: names_of(it)
            .into_iter()
            .chain(is_default(it).then(|| "default".to_string()))
            .collect(),
        needs: Vec::new(),
    });
    let mut found = Steps {
        steps: steps.collect(),
        bodies: BTreeMap::new(),
    };
    let ends: Vec<usize> = body.iter().map(|it| range(it.span()).end).collect();
    let mut add = |need: Need, moment: Moment| match moment {
        Moment::Load(at) => {
            let index = ends.partition_point(|end| *end <= at);
            if let Some(step) = found.steps.get_mut(index) {
                step.needs.push(need);
            }
        }
        Moment::Call(name) => found.bodies.entry(name).or_default().push(need),
    };

    let own = scoping
        .symbol_ids()
        .filter(|id| scoping.symbol_scope_id(*id) == scoping.root_scope_id());
    let own = own.flat_map(|symbol| {
        let name = scoping.symbol_name(symbol).to_string();
        values(source, symbol).map(move |id| (name.clone(), id))
    });
    let unknown = scoping.root_unresolved_references().iter();
    let unknown = unknown.flat_map(|(name, ids)| {
        let references = ids.iter().map(|id| scoping.get_reference(*id));
        let references = references.filter(|it| it.is_value());
        let ids = references.map(|it| it.node_id());
        let ids = ids.filter(|id| is_run(nodes.parent_kind(*id)));
        ids.map(|id| (name.to_string(), id))
    });
    let walker = Walker { source };
    for (name, id) in own.chain(unknown) {
        let at = range(nodes.kind(id).span()).start;
        // A class knows its own name in its body.
        let is_own = |it: AstKind| match it {
            AstKind::Class(it) => {
                let own = it.id.as_ref().is_some_and(|it| it.name == name.as_str());
                own && range(it.body.span).contains(&at)
            }
            _ => false,
        };
        if nodes.ancestor_kinds(id).any(is_own) {
            continue;
        }
        let (part, call) = walker.use_of(id);
        for (moment, chance) in walker.moments(id, Chance::Sure, &mut Vec::new()) {
            let need = Need {
                name: name.clone(),
                part: part.clone(),
                at,
                call,
                chance,
            };
            add(need, moment);
        }
    }
    // `new Shop()` runs what is around it too: `class Shop extends Store`.
    for node in nodes.iter() {
        let AstKind::Class(class) = node.kind() else {
            continue;
        };
        let above = class.heritage.as_ref().map(|it| &it.expression);
        if let Some(Expression::Identifier(above)) = above {
            let moments = walker.of_class(node.id(), "", Chance::Sure, &mut Vec::new());
            for (moment, chance) in moments {
                let need = Need {
                    name: above.name.to_string(),
                    part: None,
                    at: range(above.span).start,
                    call: Call::Yes,
                    chance,
                };
                add(need, moment);
            }
        }
    }
    for (name, at) in has_metadata.then(|| emitted(source)).into_iter().flatten() {
        let need = Need {
            name,
            part: None,
            at,
            call: Call::No,
            chance: Chance::Sure,
        };
        add(need, Moment::Load(at));
    }
    // Others call `export default function take()` by another name.
    for statement in body.iter().filter(|it| is_default(it)) {
        let own = names_of(statement).into_iter().next().unwrap_or_default();
        let is_part = |it: &String| *it == own || it.starts_with(&format!("{own}."));
        let parts: Vec<String> = found
            .bodies
            .keys()
            .filter(|it| is_part(it))
            .cloned()
            .collect();
        for part in parts.iter().filter(|_| own != "default" && !own.is_empty()) {
            let needs = found.bodies[part].clone();
            let part = format!("default{}", &part[own.len()..]);
            found.bodies.insert(part, needs);
        }
    }
    let lists = found.steps.iter_mut().map(|it| &mut it.needs);
    for needs in lists.chain(found.bodies.values_mut()) {
        needs.sort_by_key(|it| it.at);
    }
    found
}

/// The names of the types that a compiler writes into the code for the decorators of a class, each
/// with its place: `Shop` of `constructor(private shop: Shop)`.
pub(super) fn emitted(source: &Source) -> Vec<(String, usize)> {
    let nodes = source.semantic.nodes();
    let mut found = Vec::new();
    for node in nodes.iter() {
        let AstKind::TSTypeReference(it) = node.kind() else {
            continue;
        };
        let name = &source.program.source_text[range(it.type_name.span())];
        let (mut is_decorated, mut is_constructor, mut is_direct) = (false, false, true);
        for outer in nodes.ancestor_kinds(node.id()) {
            match outer {
                // `Shop | null` is written as `Shop`, and `Array<Shop>` as `Array`.
                AstKind::TSTypeParameterInstantiation(_) | AstKind::TSTypeLiteral(_) => {
                    is_direct = false;
                }
                AstKind::FormalParameter(it) => is_decorated |= !it.decorators.is_empty(),
                AstKind::MethodDefinition(it) => {
                    is_decorated |= !it.decorators.is_empty();
                    is_constructor = it.kind == MethodDefinitionKind::Constructor;
                }
                AstKind::PropertyDefinition(it) => is_decorated |= !it.decorators.is_empty(),
                AstKind::BlockStatement(_) | AstKind::FunctionBody(_) => is_direct = false,
                AstKind::Class(it) => {
                    is_decorated |= is_constructor && !it.decorators.is_empty();
                    break;
                }
                _ => {}
            }
        }
        if is_decorated && is_direct {
            let first = name.split('.').next().unwrap_or(name);
            found.push((first.trim().to_string(), range(it.span).start));
        }
    }
    found
}
