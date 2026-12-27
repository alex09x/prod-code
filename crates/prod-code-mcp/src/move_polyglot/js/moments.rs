/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! When the code at a place of a file runs: while the file loads, or when something calls a function.

use std::ops::Range;

use oxc_ast::AstKind;
use oxc_ast::ast::{
    Class, Expression, MethodDefinitionKind, ObjectMethodProperty, ObjectProperty, PropertyKey,
};
use oxc_semantic::{NodeId, SymbolId};
use oxc_span::GetSpan;

use super::read::{Source, range};
use super::steps::{Call, Chance, values};

/// The functions that call what they get for each element, and so at once.
const FOR_EACH: [&str; 10] = [
    "map", "flatMap", "forEach", "filter", "find", "some", "every", "reduce", "sort", "from",
];

fn is_for_each(called: &Expression) -> bool {
    matches!(called, Expression::StaticMemberExpression(it)
        if FOR_EACH.contains(&it.property.name.as_str()))
}

/// The functions of common libraries that call what they get only when somebody calls their result.
const LATER: [&str; 13] = [
    "cache",
    "connect",
    "debounce",
    "forwardRef",
    "lazy",
    "memo",
    "memoize",
    "observer",
    "once",
    "promisify",
    "styled",
    "throttle",
    "wrap",
];

pub(super) type Moments = Vec<(Moment, Chance)>;

/// When code runs.
pub(super) enum Moment {
    /// With the statement at this place, while the file loads.
    Load(usize),
    /// When something calls this.
    Call(String),
}

pub(super) struct Walker<'s, 'a> {
    pub source: &'s Source<'a>,
}

impl Walker<'_, '_> {
    /// The place of `id` with the parentheses and types around it, and what is around that.
    fn outside(&self, id: NodeId) -> (Range<usize>, NodeId) {
        let nodes = self.source.semantic.nodes();
        let (mut place, mut parent) = (range(nodes.kind(id).span()), nodes.parent_id(id));
        while let AstKind::ParenthesizedExpression(_)
        | AstKind::TSAsExpression(_)
        | AstKind::TSSatisfiesExpression(_)
        | AstKind::TSNonNullExpression(_) = nodes.kind(parent)
        {
            place = range(nodes.kind(parent).span());
            parent = nodes.parent_id(parent);
        }
        (place, parent)
    }

    /// What code does with the thing at `id`: the part that it takes of it, and whether it calls that.
    pub fn use_of(&self, id: NodeId) -> (Option<String>, Call) {
        let nodes = self.source.semantic.nodes();
        let (mut place, mut parent) = self.outside(id);
        let mut part = None;
        if let AstKind::StaticMemberExpression(it) = nodes.kind(parent)
            && range(it.object.span()) == place
        {
            part = Some(it.property.name.to_string());
            (place, parent) = self.outside(parent);
        }
        let call = match nodes.kind(parent) {
            AstKind::CallExpression(it) => match range(it.callee.span()) == place {
                true => Call::Yes,
                false => match self.chance_in(parent, &it.callee) {
                    Chance::Sure => Call::Yes,
                    chance => Call::Maybe(chance),
                },
            },
            AstKind::NewExpression(it) => match range(it.callee.span()) == place {
                true => Call::Yes,
                false => match self.chance_in(parent, &it.callee) {
                    Chance::Sure => Call::Yes,
                    chance => Call::Maybe(chance),
                },
            },
            AstKind::TaggedTemplateExpression(it) if range(it.tag.span()) == place => Call::Yes,
            _ => Call::No,
        };
        (part, call)
    }

    /// Whether the call at `id` of `called` calls the functions that it gets at once.
    fn chance_in(&self, id: NodeId, called: &Expression) -> Chance {
        let is_used = {
            let (_, parent) = self.outside(id);
            let parent = self.source.semantic.nodes().kind(parent);
            !matches!(parent, AstKind::ExpressionStatement(_))
        };
        match called {
            it if is_for_each(it) || it.is_specific_id("Promise") => Chance::Sure,
            Expression::Identifier(it) => {
                let name = it.name.as_str();
                let is_later = LATER.contains(&name)
                    || ["use", "with"].iter().any(|word| {
                        let rest = name.strip_prefix(word);
                        rest.is_some_and(|it| it.starts_with(char::is_uppercase))
                    });
                if is_used && !is_later {
                    Chance::Good
                } else {
                    Chance::Small
                }
            }
            _ => Chance::Small,
        }
    }

    /// When the code at `id` runs, and how sure that is.
    pub fn moments(&self, id: NodeId, chance: Chance, seen: &mut Vec<NodeId>) -> Moments {
        let nodes = self.source.semantic.nodes();
        let start = range(nodes.kind(id).span()).start;
        // The decorator of a parameter runs with the class.
        let mut is_of_class = false;
        for outer in nodes.ancestor_ids(id) {
            match nodes.kind(outer) {
                AstKind::Decorator(_) => is_of_class = true,
                AstKind::Class(_) => is_of_class = false,
                _ if is_of_class => {}
                AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => {
                    return self.of_function(outer, chance, seen);
                }
                // The value of a field is made with the object.
                AstKind::PropertyDefinition(it) if !it.r#static => {
                    let value = it.value.as_ref().map(|it| range(it.span()));
                    if value.is_some_and(|it| it.contains(&start)) {
                        return self.of_class(outer, "", chance, seen);
                    }
                }
                _ => {}
            }
        }
        vec![(Moment::Load(start), chance)]
    }

    /// The same for the code in the function at `id`.
    fn of_function(&self, id: NodeId, chance: Chance, seen: &mut Vec<NodeId>) -> Moments {
        if seen.contains(&id) {
            return Vec::new();
        }
        seen.push(id);
        let nodes = self.source.semantic.nodes();
        let own = match nodes.kind(id) {
            // Its code waits for the first `next()`.
            AstKind::Function(it) if it.generator => return Vec::new(),
            AstKind::Function(it) => it.id.as_ref().and_then(|it| it.symbol_id.get()),
            _ => None,
        };
        let (place, parent) = self.outside(id);
        match nodes.kind(parent) {
            // `(() => { … })()` and `names.map((name) => …)`.
            AstKind::CallExpression(it) => {
                let own = match range(it.callee.span()) == place {
                    true => Chance::Sure,
                    false => self.chance_in(parent, &it.callee),
                };
                self.moments(parent, chance.min(own), seen)
            }
            AstKind::NewExpression(it) => {
                let own = self.chance_in(parent, &it.callee);
                self.moments(parent, chance.min(own), seen)
            }
            AstKind::VariableDeclarator(_) => self.of_variable(parent, "", chance, seen),
            AstKind::MethodDefinition(it) => match (it.kind, part_of(&it.key)) {
                (MethodDefinitionKind::Constructor, _) => self.of_class(parent, "", chance, seen),
                (MethodDefinitionKind::Method, Some(part)) if it.r#static => {
                    self.of_class(parent, &part, chance, seen)
                }
                _ => Vec::new(),
            },
            AstKind::PropertyDefinition(it) => match part_of(&it.key) {
                Some(part) if it.r#static => self.of_class(parent, &part, chance, seen),
                _ => Vec::new(),
            },
            // `const loader = { load() { … }, make: () => … };`
            AstKind::ObjectProperty(ObjectProperty { key, .. })
            | AstKind::ObjectMethodProperty(ObjectMethodProperty { key, .. }) => {
                let (_, variable) = self.outside(nodes.parent_id(parent));
                part_of(key).map_or_else(Vec::new, |part| {
                    self.of_variable(variable, &part, chance, seen)
                })
            }
            AstKind::ExportDefaultDeclaration(_) if own.is_none() => {
                vec![(Moment::Call("default".to_string()), chance)]
            }
            _ => own.map_or_else(Vec::new, |it| self.of_name(it, "", chance, seen)),
        }
    }

    /// The same for what a variable at `id` has as its value, or as a part of that.
    fn of_variable(
        &self,
        id: NodeId,
        part: &str,
        chance: Chance,
        seen: &mut Vec<NodeId>,
    ) -> Moments {
        match self.source.semantic.nodes().kind(id) {
            AstKind::VariableDeclarator(it) => {
                let name = it.id.get_binding_identifier();
                let symbol = name.and_then(|it| it.symbol_id.get());
                symbol.map_or_else(Vec::new, |it| self.of_name(it, part, chance, seen))
            }
            AstKind::ExportDefaultDeclaration(_) => {
                vec![(Moment::Call(format!("default{part}")), chance)]
            }
            _ => Vec::new(),
        }
    }

    /// The same for what runs when a part of the class is called that the node at `inside` is in or is.
    pub fn of_class(
        &self,
        inside: NodeId,
        part: &str,
        chance: Chance,
        seen: &mut Vec<NodeId>,
    ) -> Moments {
        // The value of a field can make another object of the class.
        if seen.contains(&inside) {
            return Vec::new();
        }
        seen.push(inside);
        let nodes = self.source.semantic.nodes();
        let class_at = |id: NodeId| match nodes.kind(id) {
            AstKind::Class(it) => Some((id, it)),
            _ => None,
        };
        let above = || nodes.ancestor_ids(inside).find_map(class_at);
        let class: Option<(NodeId, &Class)> = class_at(inside).or_else(above);
        let Some((id, class)) = class else {
            return Vec::new();
        };
        match class.id.as_ref().and_then(|it| it.symbol_id.get()) {
            Some(symbol) => self.of_name(symbol, part, chance, seen),
            None => self.of_variable(self.outside(id).1, part, chance, seen),
        }
    }

    /// The same for what is called by the name of `symbol`, or as a part of it.
    fn of_name(
        &self,
        symbol: SymbolId,
        part: &str,
        chance: Chance,
        seen: &mut Vec<NodeId>,
    ) -> Moments {
        let scoping = self.source.semantic.scoping();
        if scoping.symbol_scope_id(symbol) == scoping.root_scope_id() {
            let name = format!("{}{part}", scoping.symbol_name(symbol));
            return vec![(Moment::Call(name), chance)];
        }
        // Nobody but the code around it can call it.
        let mut found = Vec::new();
        for id in values(self.source, symbol) {
            let (used, call) = self.use_of(id);
            let used = used.map_or(String::new(), |it| format!(".{it}"));
            let own = match call {
                Call::No => continue,
                Call::Maybe(own) => own,
                Call::Yes => Chance::Sure,
            };
            if used == part {
                found.extend(self.moments(id, chance.min(own), seen));
            }
        }
        found
    }
}

/// `.load` for the name of a method.
fn part_of(key: &PropertyKey) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(it) => Some(format!(".{}", it.name)),
        _ => None,
    }
}
