/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! What a Python module does while it loads, one step after the other, and what its functions do when
//! something calls them.

use std::collections::BTreeMap;
use std::ops::Range;

use super::bound::bound;
use super::module::{Import, is_for_types};
use super::read::{Node, Source, all, children, declared, field, span, statements};
use super::scope::{Use, is_only_typed};

/// A name that code needs when it runs.
#[derive(Clone, Debug)]
pub(super) struct Need {
    pub name: String,
    /// `Base` of `models.Base`.
    pub parts: Vec<String>,
    pub at: usize,
    pub is_called: bool,
}

impl Need {
    fn of(it: &Use) -> Self {
        Self {
            name: it.name.clone(),
            parts: it.parts.clone(),
            at: it.span.start,
            is_called: it.is_called,
        }
    }
}

/// One thing that the module does while it loads.
#[derive(Clone, Debug)]
pub(super) struct Step {
    pub span: Range<usize>,
    /// The import that it is, by its place in the list of them.
    pub import: Option<usize>,
    pub needs: Vec<Need>,
    /// The names that it gives a value.
    pub binds: Vec<String>,
    /// It runs only when the file is the program.
    pub is_main: bool,
}

/// One thing that a function does.
#[derive(Clone, Debug)]
pub(super) enum Act {
    /// The import by its place in the list of them.
    Import(usize),
    Need(Need),
}

/// What runs when something calls a part of the module.
#[derive(Default)]
pub(super) struct Bodies {
    /// By names like `make` and `Shop.make`.
    pub functions: BTreeMap<String, Vec<Act>>,
    /// The classes with those that they are made of.
    pub bases: BTreeMap<String, Vec<Vec<String>>>,
    /// The classes of the objects that the module makes: `Shop` for `shop = Shop()`.
    pub objects: BTreeMap<String, Vec<String>>,
}

/// Whether this is the condition in `if __name__ == "__main__":`.
pub(super) fn is_for_main(source: &Source, condition: Option<Node>) -> bool {
    condition.is_some_and(|it| source.text[span(it)].contains("__name__"))
}

fn is_types_block(source: &Source, node: Node) -> bool {
    node.kind() == "if_statement" && is_for_types(source, field(node, "condition"))
}

/// The parts of `node` that do not run with it: functions, and what is there for the type checker.
fn asleep(source: &Source, node: Node) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    for it in all(node) {
        match it.kind() {
            "function_definition" | "lambda" => found.extend(field(it, "body").map(span)),
            _ if it != node && is_types_block(source, it) => {
                found.extend(field(it, "consequence").map(span));
            }
            _ => {}
        }
    }
    found
}

struct Steps<'s, 't> {
    source: &'s Source<'t>,
    imports: &'s [Import],
    uses: &'s [Use],
    has_late_types: bool,
    steps: Vec<Step>,
}

/// The steps of the module that `source` is.
pub(super) fn steps(
    source: &Source,
    imports: &[Import],
    uses: &[Use],
    has_late_types: bool,
) -> Vec<Step> {
    let mut steps = Steps {
        source,
        imports,
        uses,
        has_late_types,
        steps: Vec::new(),
    };
    steps.add(source.root, false);
    steps.steps
}

impl<'t> Steps<'_, 't> {
    fn is_run(&self, it: &Use) -> bool {
        !(it.is_type && (self.has_late_types || it.is_quoted))
    }

    /// What the code at `span` needs when it runs, but for the parts in `without`.
    fn needs(&self, span: &Range<usize>, without: &[Range<usize>]) -> Vec<Need> {
        let inside = self.uses.iter().filter(|it| {
            span.contains(&it.span.start)
                && self.is_run(it)
                && !without.iter().any(|other| other.contains(&it.span.start))
        });
        inside.map(Need::of).collect()
    }

    fn add(&mut self, block: Node<'t>, is_main: bool) {
        for statement in statements(block) {
            let whole = span(statement);
            let import = self.imports.iter().position(|it| it.span == whole);
            let blocks: Vec<Node> = blocks_of(statement);
            let inner: Vec<Range<usize>> = blocks.iter().map(|it| span(*it)).collect();
            let is_types = is_types_block(self.source, statement);
            let is_outside = |place: &usize| !inner.iter().any(|it| it.contains(place));
            let names = bound(self.source, statement).names.into_iter();
            let names = names.filter(|(_, places)| places.iter().any(is_outside));
            let is_silent = import.is_some() || is_only_typed(statement);
            let binds = names
                .filter(|_| !is_silent)
                .map(|(name, _)| name.to_string());
            let binds: Vec<String> = binds.collect();
            let mut without = asleep(self.source, statement);
            without.extend(inner);
            let mut needs = self.needs(&whole, &without);
            needs.extend(self.of_bases(statement));
            self.steps.push(Step {
                needs,
                span: whole,
                import,
                binds,
                is_main,
            });
            if declared(statement).is_some() {
                continue;
            }
            let is_main = is_main
                || (statement.kind() == "if_statement"
                    && is_for_main(self.source, field(statement, "condition")));
            for (index, block) in blocks.into_iter().enumerate() {
                if !(is_types && index == 0) {
                    self.add(block, is_main);
                }
            }
        }
    }

    /// `class Order(Model)` calls `Model.__init_subclass__`.
    fn of_bases(&self, statement: Node<'t>) -> Vec<Need> {
        let class = declared(statement).filter(|it| it.kind() == "class_definition");
        let bases = class.and_then(|it| field(it, "superclasses"));
        let bases = bases.into_iter().flat_map(children);
        let bases = bases.filter_map(|it| {
            let parts = dotted(self.source, it)?;
            let (name, parts) = parts.split_first()?;
            let mut parts = parts.to_vec();
            parts.push("__init_subclass__".to_string());
            Some(Need {
                name: name.clone(),
                parts,
                at: it.start_byte(),
                is_called: true,
            })
        });
        bases.collect()
    }
}

/// The names of `a.b`.
pub(super) fn dotted(source: &Source, node: Node) -> Option<Vec<String>> {
    match node.kind() {
        "identifier" => Some(vec![source.text[span(node)].to_string()]),
        "attribute" => {
            let mut parts = dotted(source, field(node, "object")?)?;
            parts.push(source.text[span(field(node, "attribute")?)].to_string());
            Some(parts)
        }
        _ => None,
    }
}

/// Where the first call stands that runs while the module loads, for what it does and not for its
/// result.
pub(super) fn acts_at(source: &Source) -> Option<usize> {
    fn first(source: &Source, block: Node) -> Option<usize> {
        let mut inside = statements(block).into_iter();
        inside.find_map(|it| {
            let condition = field(it, "condition");
            if it.kind() == "if_statement"
                && (is_for_main(source, condition) || is_for_types(source, condition))
            {
                return None;
            }
            let mut parts = children(it);
            let is_call = parts.any(|it| matches!(it.kind(), "call" | "await"));
            if it.kind() == "expression_statement" && is_call {
                return Some(it.start_byte());
            }
            blocks_of(it).into_iter().find_map(|it| first(source, it))
        })
    }
    first(source, source.root)
}

/// Whether nothing behind `statement` runs: `while True:` without a `break`, or `sys.exit()`.
pub(super) fn is_endless(source: &Source, statement: Node) -> bool {
    let text = source.text[span(statement)].trim_start();
    match statement.kind() {
        "while_statement" => {
            let condition = field(statement, "condition").map(span);
            let condition = condition.map_or("", |it| &source.text[it]);
            let has_end = all(statement)
                .iter()
                .any(|it| it.kind() == "break_statement");
            ["True", "1"].contains(&condition) && !has_end
        }
        "raise_statement" => true,
        "expression_statement" => {
            let ends = ["sys.exit(", "exit(", "quit(", "os._exit("];
            ends.iter().any(|it| text.starts_with(it))
        }
        _ => false,
    }
}

/// The blocks of an `if`, a `try` or a loop, without those of the statements in them.
pub(super) fn blocks_of(statement: Node) -> Vec<Node> {
    if declared(statement).is_some() {
        return Vec::new();
    }
    let mut found = Vec::new();
    for child in children(statement) {
        match child.kind() {
            "block" => found.push(child),
            "elif_clause" | "else_clause" | "except_clause" | "finally_clause" | "case_clause" => {
                found.extend(blocks_of(child));
            }
            _ => {}
        }
    }
    found
}

/// What the functions and classes of the module do.
pub(super) fn bodies(
    source: &Source,
    imports: &[Import],
    uses: &[Use],
    has_late_types: bool,
) -> Bodies {
    let steps = Steps {
        source,
        imports,
        uses,
        has_late_types,
        steps: Vec::new(),
    };
    let mut found = Bodies::default();
    let mut next = vec![source.root];
    while let Some(block) = next.pop() {
        for statement in statements(block) {
            next.extend(blocks_of(statement));
            steps.object(statement, &mut found);
            let Some(node) = declared(statement) else {
                continue;
            };
            let name = field(node, "name").map_or("", |it| source.text_of(it));
            if node.kind() == "function_definition" {
                let acts = steps.acts(node);
                found.functions.insert(name.to_string(), acts);
                continue;
            }
            let bases = field(node, "superclasses").into_iter().flat_map(children);
            let bases = bases.filter_map(|it| dotted(source, it)).collect();
            found.bases.insert(name.to_string(), bases);
            let inside = field(node, "body").map(statements).unwrap_or_default();
            for method in inside.into_iter().filter_map(declared) {
                let own = field(method, "name").map_or("", |it| source.text_of(it));
                if method.kind() == "function_definition" {
                    let acts = steps.acts(method);
                    found.functions.insert(format!("{name}.{own}"), acts);
                }
            }
        }
    }
    found
}

impl<'t> Steps<'_, 't> {
    /// What the body of a function does when it is called. One with `yield` waits for the first value
    /// that somebody asks for.
    fn acts(&self, function: Node<'t>) -> Vec<Act> {
        let Some(body) = field(function, "body") else {
            return Vec::new();
        };
        let without = asleep(self.source, body);
        let is_here = |at: usize| !without.iter().any(|it| it.contains(&at));
        let is_later = children(function).any(|it| it.kind() == "async")
            || all(body)
                .into_iter()
                .any(|it| it.kind() == "yield" && is_here(it.start_byte()));
        if is_later {
            return Vec::new();
        }
        let whole = span(body);
        let needs = self.needs(&whole, &without).into_iter();
        let mut acts: Vec<(usize, Act)> = needs.map(|it| (it.at, Act::Need(it))).collect();
        let imports = self.imports.iter().enumerate();
        let imports =
            imports.filter(|(_, it)| whole.contains(&it.span.start) && is_here(it.span.start));
        acts.extend(imports.map(|(index, it)| (it.span.start, Act::Import(index))));
        acts.sort_by_key(|(at, _)| *at);
        acts.into_iter().map(|(_, it)| it).collect()
    }

    /// `shop = Shop()`, also below an `if`.
    fn object(&self, statement: Node<'t>, found: &mut Bodies) {
        let assigned = children(statement).find(|it| it.kind() == "assignment");
        let made = assigned.and_then(|it| {
            let name = field(it, "left").filter(|it| it.kind() == "identifier")?;
            let call = field(it, "right").filter(|it| it.kind() == "call")?;
            let class = dotted(self.source, field(call, "function")?)?;
            Some((self.source.text_of(name).to_string(), class))
        });
        found.objects.extend(made);
    }
}
