/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a Python file has: its imports, the names of its module, and what it does while it loads.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use super::bound::{bound, local_of};
use super::lists::{Listed, list_of};
use super::read::{
    Node, Source, all, around, children, field, fields, span, statements, string_text,
};
use super::scope::{Use, uses};
use super::steps::{Act, Bodies, Need, Step, acts_at, bodies, is_endless, steps};

/// Where an import stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Place {
    /// At the top of the module.
    Top,
    /// In `if TYPE_CHECKING:`, and gone when the code runs.
    Types,
    /// In a `try` or an `if` of the module, which starts there.
    Guarded(usize),
    /// In a function or a class.
    Inside,
}

/// `take`, or `take as pull`, in an import.
#[derive(Clone, Debug)]
pub(super) struct Entry {
    pub span: Range<usize>,
    /// `a.b` in `import a.b`.
    pub name: String,
    pub local: String,
    pub has_alias: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Import {
    pub span: Range<usize>,
    /// The place of `..util.a` in `from ..util.a import take`.
    pub module: Option<Range<usize>>,
    /// Its text without blanks.
    pub written: String,
    pub entries: Vec<Entry>,
    pub is_star: bool,
    pub place: Place,
}

/// A text like `"shop.a.take"` or `"shop.a:take"`, which can name something of a module.
#[derive(Clone, Debug)]
pub(super) struct Text {
    /// Where it starts, behind its quote.
    pub at: usize,
    pub text: String,
    /// It is meant so, and is no key like `"cache.clear"`.
    pub is_path: bool,
}

/// The functions that take the path of something as a text.
const TAKE_PATHS: [&str; 7] = [
    "patch",
    "setattr",
    "delattr",
    "import_string",
    "locate",
    "resolve_name",
    "run",
];

impl Text {
    fn of(source: &Source, node: Node) -> Option<Self> {
        let text = string_text(source, node)?;
        let is_sign = |c: char| matches!(c, '.' | ':');
        let is_path = |c: char| c.is_alphanumeric() || c == '_' || is_sign(c);
        let signs = text.chars().filter(|c| is_sign(*c)).count();
        if signs == 0 || text.starts_with(is_sign) || !text.chars().all(is_path) {
            return None;
        }
        let call = around(node).find(|it| it.kind() == "call");
        let called = call.and_then(|it| field(it, "function"));
        let called = called.map_or("", |it| source.text_of(it));
        let called = called.rsplit('.').next().unwrap_or(called);
        Some(Self {
            at: node.start_byte() + source.text_of(node).find(text)?,
            text: text.to_string(),
            is_path: signs > 1 || TAKE_PATHS.contains(&called),
        })
    }
}

#[derive(Default)]
pub(super) struct Module {
    pub imports: Vec<Import>,
    /// The names that something but an import binds, each with the first place.
    pub own: BTreeMap<String, usize>,
    pub listed: Option<Listed>,
    pub steps: Vec<Step>,
    pub bodies: Bodies,
    /// Where it first does something while it loads, and does not only bind a name.
    pub acts_at: Option<usize>,
    /// The statement at which its loading stays, or ends the program.
    pub endless_at: Option<usize>,
    pub uses: Vec<Use>,
    /// It can have names that nobody sees here, by `__getattr__` or `globals()`.
    pub is_open: bool,
    /// `from __future__ import annotations`: they are not looked at when the code runs.
    pub has_late_types: bool,
    /// The texts in it that could name something of another module.
    pub texts: Vec<Text>,
    pub has_errors: bool,
}

/// Whether this is the condition in `if TYPE_CHECKING:`.
pub(super) fn is_for_types(source: &Source, condition: Option<Node>) -> bool {
    let text = condition.map_or("", |it| &source.text[span(it)]);
    text.rsplit('.').next() == Some("TYPE_CHECKING")
}

fn place_of(source: &Source, statement: Node) -> Place {
    let mut place = Place::Top;
    let mut inner = statement;
    for node in around(statement) {
        match node.kind() {
            "function_definition" | "class_definition" | "lambda" => return Place::Inside,
            "module" | "block" | "ERROR" => {}
            "if_statement" => {
                let is_first = field(node, "consequence") == Some(inner);
                let is_types = is_first && is_for_types(source, field(node, "condition"));
                place = match is_types {
                    true => Place::Types,
                    false => Place::Guarded(node.start_byte()),
                };
            }
            _ => place = Place::Guarded(node.start_byte()),
        }
        inner = node;
    }
    place
}

fn import_of(source: &Source, node: Node) -> Import {
    let module = field(node, "module_name");
    let future = (node.kind() == "future_import_statement").then_some("__future__");
    let written = module.map_or(future.unwrap_or_default(), |it| &source.text[span(it)]);
    let entries = fields(node, "name").into_iter().filter_map(|it| {
        let has_alias = it.kind() == "aliased_import";
        let name = if has_alias { field(it, "name")? } else { it };
        Some(Entry {
            span: span(it),
            name: source.text_of(name).split_whitespace().collect(),
            local: source.text_of(local_of(it)?).to_string(),
            has_alias,
        })
    });
    Import {
        span: span(node),
        module: module.map(span),
        written: written.split_whitespace().collect(),
        entries: entries.collect(),
        is_star: children(node).any(|it| it.kind() == "wildcard_import"),
        place: place_of(source, node),
    }
}

impl Module {
    pub fn of(source: &Source) -> Self {
        let nodes = all(source.root);
        let is_import = |it: &&Node| {
            let kinds = [
                "import_statement",
                "import_from_statement",
                "future_import_statement",
            ];
            kinds.contains(&it.kind())
        };
        let imports: Vec<Import> = nodes
            .iter()
            .filter(is_import)
            .map(|it| import_of(source, *it))
            .collect();
        let uses = uses(source);
        let has_late_types = imports.iter().any(|it| {
            it.written == "__future__" && it.entries.iter().any(|it| it.name == "annotations")
        });
        let steps = steps(source, &imports, &uses, has_late_types);
        let bodies = bodies(source, &imports, &uses, has_late_types);
        let mut own: BTreeMap<String, usize> = BTreeMap::new();
        for (name, places) in bound(source, source.root).names {
            let is_own = |place: &usize| !imports.iter().any(|it| it.span.contains(place));
            if let Some(first) = places.into_iter().filter(is_own).min() {
                own.insert(name.to_string(), first);
            }
        }
        let is_open = own.contains_key("__getattr__")
            || uses
                .iter()
                .any(|it| ["globals", "exec"].contains(&it.name.as_str()));
        let mut body = statements(source.root).into_iter();
        let endless = body.find(|it| is_endless(source, *it));
        let texts = nodes.iter().filter(|it| it.kind() == "string");
        let texts = texts.filter_map(|it| Text::of(source, *it));
        Self {
            texts: texts.collect(),
            own,
            listed: list_of(source),
            steps,
            bodies,
            acts_at: acts_at(source),
            endless_at: endless.map(|it| it.start_byte()),
            is_open,
            has_late_types,
            has_errors: source.root.has_error(),
            imports,
            uses,
        }
    }

    /// The first step that needs `name`, itself or by a function of the module that it calls.
    pub fn first_use(&self, name: &str) -> Option<&Step> {
        let mut steps = self.steps.iter();
        steps.find(|it| {
            it.needs
                .iter()
                .any(|it| self.leads(it, name, &mut BTreeSet::new()))
        })
    }

    /// The first step whose code can come to `name`, when each function and class that it names runs as
    /// a whole. With `is_wide` a class that is made of others does so too, for one of them can call it.
    pub fn first_reach(&self, name: &str, is_wide: bool) -> Option<&Step> {
        let mut steps = self.steps.iter().filter(|it| it.import.is_none());
        steps.find(|step| {
            let mut parts = step.needs.iter().filter_map(|it| it.parts.last());
            let is_whole = is_wide && parts.any(|it| it == "__init_subclass__");
            let mut next: Vec<&str> = match is_whole {
                true => self.used_in(step).collect(),
                false => step.needs.iter().map(|it| it.name.as_str()).collect(),
            };
            let mut seen = BTreeSet::new();
            while let Some(one) = next.pop() {
                if one == name {
                    return true;
                }
                if seen.insert(one) {
                    let binds = |it: &&Step| it.binds.iter().any(|it| it == one);
                    let made = self.steps.iter().filter(|it| it.import.is_none());
                    next.extend(made.filter(binds).flat_map(|it| self.used_in(it)));
                }
            }
            false
        })
    }

    /// The names in all the code of a step.
    fn used_in<'m>(&'m self, step: &'m Step) -> impl Iterator<Item = &'m str> {
        let uses = self.uses.iter();
        let inside = uses.filter(|it| step.span.contains(&it.span.start));
        inside.map(|it| it.name.as_str())
    }

    fn leads(&self, need: &Need, name: &str, seen: &mut BTreeSet<String>) -> bool {
        if need.name == name {
            return true;
        }
        let called = Some(need).filter(|it| it.is_called);
        let called = called.map(|it| self.called_by(it)).unwrap_or_default();
        called.into_iter().any(|body| {
            let acts = self.bodies.functions.get(&body).into_iter().flatten();
            seen.insert(body.clone())
                && acts.into_iter().any(|it| match it {
                    Act::Need(need) => self.leads(need, name, seen),
                    Act::Import(_) => false,
                })
        })
    }

    /// The functions of the module that run when `need` is called.
    fn called_by(&self, need: &Need) -> Vec<String> {
        let (class, methods) = match self.bodies.objects.get(&need.name) {
            Some(class) if !need.parts.is_empty() => (class.join("."), &need.parts[..1]),
            _ => (need.name.clone(), &need.parts[..need.parts.len().min(1)]),
        };
        if !self.bodies.bases.contains_key(&class) {
            return vec![class]
                .into_iter()
                .filter(|_| need.parts.is_empty())
                .collect();
        }
        let makers = ["__new__", "__init__", "__post_init__"].map(String::from);
        let methods = if methods.is_empty() {
            &makers[..]
        } else {
            methods
        };
        // A class has the methods of those that it is made of.
        let (mut classes, mut next) = (Vec::new(), vec![class]);
        while let Some(one) = next.pop().filter(|_| classes.len() < 20) {
            let bases = self.bodies.bases.get(&one).into_iter().flatten();
            next.extend(bases.map(|it| it.join(".")));
            classes.push(one);
        }
        let all = classes.iter().flat_map(|class| {
            methods
                .iter()
                .map(move |method| format!("{class}.{method}"))
        });
        all.collect()
    }

    /// The import that binds `name` in the module, and its entry there.
    pub fn import_of(&self, name: &str) -> Vec<(&Import, &Entry)> {
        let of_module = self.imports.iter().filter(|it| it.place != Place::Inside);
        let entries = of_module.flat_map(|it| it.entries.iter().map(move |entry| (it, entry)));
        entries.filter(|(_, entry)| entry.local == name).collect()
    }

    pub fn binds(&self, name: &str) -> bool {
        self.own.contains_key(name) || !self.import_of(name).is_empty()
    }

    /// The same when the code runs, and what is there for the type checker alone is not.
    pub fn binds_at_run(&self, name: &str) -> bool {
        let mut imports = self.import_of(name).into_iter();
        self.own.contains_key(name) || imports.any(|(it, _)| it.place != Place::Types)
    }

    /// Whether a star shows `name`, which the module has. With a list that nobody can read here it
    /// can do that.
    pub fn shows(&self, name: &str) -> bool {
        let is_public = !name.starts_with('_');
        match &self.listed {
            Some(listed) => listed.has(name) || (listed.is_open && is_public),
            None => is_public,
        }
    }
}

#[cfg(test)]
#[path = "tests/module.rs"]
mod tests;
