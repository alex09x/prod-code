/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Which names in Python code are those of its module, and whether they are needed while it loads.

use std::collections::BTreeSet;
use std::ops::Range;

use super::bound::{COMPREHENSIONS, bound, parts_of_pattern};
use super::read::{Node, Source, all, children, field, statements, targets};
use super::types::{MADE_OF_TYPES, typing_in};

/// A name of the module in the code.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Use {
    pub name: String,
    pub span: Range<usize>,
    /// Where the function starts in whose body it is, the outermost one. None when it runs with the
    /// module.
    pub within: Option<usize>,
    /// It is in an annotation.
    pub is_type: bool,
    /// It is in the text of one, `x: "Basket"`.
    pub is_quoted: bool,
    /// It is called there, or decorates something. With `parts` it is the last one of them.
    pub is_called: bool,
    /// `b` and `c` of `a.b.c`.
    pub parts: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Function,
    /// Its names are not known in its functions.
    Class,
    /// `T` of `def take[T](x: T)`.
    Types,
}

struct Scope {
    kind: Kind,
    names: BTreeSet<String>,
}

pub(super) struct Walker<'s, 't> {
    pub source: &'s Source<'t>,
    /// The names of `typing` and of what the file has from there.
    typing: BTreeSet<&'t str>,
    scopes: Vec<Scope>,
    pub function: Option<usize>,
    pub is_type: bool,
    /// In `Optional["Basket"]`, which is a type outside of an annotation.
    pub is_alias: bool,
    is_called: bool,
    /// `b` and `c` of `a.b.c`, on the way to `a`.
    parts: Vec<String>,
    /// What has been visited already.
    outside: Option<Node<'t>>,
    pub uses: Vec<Use>,
}

/// The names of the module that its code uses, in the order of the text.
pub(super) fn uses(source: &Source) -> Vec<Use> {
    let mut walker = Walker {
        source,
        typing: typing_in(source),
        scopes: Vec::new(),
        function: None,
        is_type: false,
        is_alias: false,
        is_called: false,
        parts: Vec::new(),
        outside: None,
        uses: Vec::new(),
    };
    walker.visit(source.root);
    walker.uses.sort_by_key(|it| it.span.start);
    walker.uses
}

/// The functions that call what they get at once.
const EAGER: [&str; 7] = ["map", "filter", "sorted", "min", "max", "reduce", "list"];

/// The last name of `a` or `a.b`.
pub(super) fn last_name<'t>(source: &Source<'t>, node: Node<'t>) -> &'t str {
    let text = source.text_of(node);
    text.rsplit('.').next().unwrap_or(text).trim()
}

impl<'t> Walker<'_, 't> {
    pub fn visit(&mut self, node: Node<'t>) {
        if self.outside == Some(node) {
            return;
        }
        let is_called = std::mem::take(&mut self.is_called);
        let parts = std::mem::take(&mut self.parts);
        match node.kind() {
            "identifier" => self.name(node, is_called, parts),
            "comment"
            | "import_statement"
            | "import_from_statement"
            | "future_import_statement"
            | "global_statement"
            | "nonlocal_statement" => {}
            "attribute" => {
                let name = field(node, "attribute").map(|it| self.source.text_of(it));
                self.parts = name.into_iter().map(String::from).chain(parts).collect();
                self.is_called = is_called;
                self.visit_fields(node, &["object"]);
                self.parts.clear();
            }
            "keyword_argument" | "named_expression" => self.visit_fields(node, &["value"]),
            "call" => self.call(node),
            "decorator" => {
                for child in children(node).filter(|it| it.is_named()) {
                    self.is_called = true;
                    self.visit(child);
                }
            }
            "assignment" => {
                self.target(field(node, "left"));
                self.visit_fields(node, &["type", "right"]);
            }
            "for_statement" | "for_in_clause" => {
                let left = field(node, "left");
                self.target(left);
                for child in children(node).filter(|it| Some(*it) != left) {
                    self.visit(child);
                }
            }
            "as_pattern" | "except_clause" => {
                let alias = field(node, "alias");
                self.target(alias);
                for child in children(node).filter(|it| Some(*it) != alias) {
                    self.visit(child);
                }
            }
            "as_pattern_target" => self.target(Some(node)),
            "case_pattern" => {
                for used in parts_of_pattern(node).1 {
                    self.pattern(used);
                }
            }
            "type" => self.typed(node),
            "type_alias_statement" => {
                if let Some(right) = field(node, "right") {
                    self.typed(right);
                }
            }
            "generic_type" | "subscript" if self.is_type || self.is_alias => self.generic(node),
            "string" if self.is_type || self.is_alias => self.quoted(node),
            "subscript" => {
                let name = field(node, "value").map_or("", |it| last_name(self.source, it));
                self.is_alias = MADE_OF_TYPES.contains(&name);
                match self.is_alias {
                    true => self.generic(node),
                    false => self.visit_children(node),
                }
                self.is_alias = false;
            }
            "function_definition" => self.function(node),
            "class_definition" => self.class(node),
            "block" if self.scopes.last().is_some_and(|it| it.kind == Kind::Class) => {
                self.class_body(node);
            }
            "lambda" => {
                let parameters = field(node, "parameters");
                let names = self.parameters(parameters);
                self.inside(Kind::Function, names, |it| it.visit_fields(node, &["body"]));
            }
            kind if COMPREHENSIONS.contains(&kind) => {
                let clauses = children(node).filter(|it| it.kind() == "for_in_clause");
                let clauses: Vec<Node> = clauses.collect();
                // The first `rows` of `[row for row in rows]` is looked up outside.
                let first = clauses.first().and_then(|it| field(*it, "right"));
                if let Some(first) = first {
                    self.visit(first);
                }
                let left = clauses.iter().filter_map(|it| field(*it, "left"));
                let left = left.flat_map(targets);
                let names = left.map(|it| self.source.text_of(it).to_string()).collect();
                let was = std::mem::replace(&mut self.outside, first);
                self.inside(Kind::Function, names, |it| it.visit_children(node));
                self.outside = was;
            }
            _ => self.visit_children(node),
        }
    }

    pub fn visit_children(&mut self, node: Node<'t>) {
        for child in children(node) {
            self.visit(child);
        }
    }

    fn visit_fields(&mut self, node: Node<'t>, names: &[&str]) {
        for child in names.iter().filter_map(|name| field(node, name)) {
            let (parts, is_called) = (self.parts.clone(), self.is_called);
            self.visit(child);
            (self.parts, self.is_called) = (parts, is_called);
        }
    }

    fn call(&mut self, node: Node<'t>) {
        let called = field(node, "function");
        let name = called.map_or("", |it| last_name(self.source, it));
        let first = called.map_or("", |it| self.source.text_of(it));
        let first = first.split('.').next().unwrap_or(first).trim();
        // There is a `cast` in SQL too.
        let is_typing = self.typing.contains(first);
        if let Some(called) = called {
            self.is_called = true;
            self.visit(called);
            self.is_called = false;
        }
        let arguments = field(node, "arguments");
        // `sum(it for it in rows)` has no list of them.
        if let Some(only) = arguments.filter(|it| COMPREHENSIONS.contains(&it.kind())) {
            return self.visit(only);
        }
        let arguments = arguments.into_iter().flat_map(children);
        for (index, argument) in arguments.filter(|it| it.is_named()).enumerate() {
            let key = field(argument, "name").map_or("", |it| self.source.text_of(it));
            let value = match argument.kind() {
                "keyword_argument" => field(argument, "value"),
                _ => Some(argument),
            };
            let Some(value) = value else { continue };
            // `cast("Basket", it)` and `TypeVar("T", bound="Basket")`
            let is_type = match name {
                "cast" => index == 0 || key == "typ",
                "ForwardRef" => index == 0,
                "TypeVar" => key == "bound" || (key.is_empty() && index > 0),
                _ => false,
            };
            if is_type && is_typing && value.kind() == "string" {
                self.quoted(value);
                continue;
            }
            self.is_called =
                EAGER.contains(&name) && matches!(value.kind(), "identifier" | "attribute");
            self.visit(value);
        }
    }

    /// What gets a value: `a` is no use of it, and `a.b` and `a[b]` are.
    fn target(&mut self, node: Option<Node<'t>>) {
        let Some(node) = node else { return };
        match node.kind() {
            "identifier" => {}
            "attribute" | "subscript" => self.visit(node),
            _ => children(node).for_each(|it| self.target(Some(it))),
        }
    }

    fn inside(&mut self, kind: Kind, names: BTreeSet<String>, visit: impl FnOnce(&mut Self)) {
        self.scopes.push(Scope { kind, names });
        visit(self);
        self.scopes.pop();
    }

    /// The names of the parameters. Their types and defaults belong to the code around.
    fn parameters(&mut self, parameters: Option<Node<'t>>) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        for parameter in parameters.into_iter().flat_map(children) {
            self.visit_fields(parameter, &["type", "value"]);
            let own = match parameter.kind() {
                "default_parameter" | "typed_default_parameter" => field(parameter, "name"),
                "typed_parameter" => children(parameter).find(|it| it.is_named()),
                _ => Some(parameter),
            };
            let own = own.map(targets).unwrap_or_default().into_iter();
            names.extend(own.map(|it| self.source.text_of(it).to_string()));
        }
        names
    }

    /// `T` of `def take[T](x: T)`.
    fn type_names(&self, node: Node<'t>) -> BTreeSet<String> {
        let types = field(node, "type_parameters")
            .into_iter()
            .flat_map(children);
        let names = types.filter_map(|it| all(it).into_iter().find(|it| it.kind() == "identifier"));
        names
            .map(|it| self.source.text_of(it).to_string())
            .collect()
    }

    fn function(&mut self, node: Node<'t>) {
        let types = self.type_names(node);
        self.inside(Kind::Types, types, |it| {
            it.visit_fields(node, &["type_parameters"]);
            let mut names = it.parameters(field(node, "parameters"));
            it.visit_fields(node, &["return_type"]);
            let Some(body) = field(node, "body") else {
                return;
            };
            let own = bound(it.source, body).names.into_keys();
            names.extend(own.map(String::from));
            let around = it.function;
            it.function = around.or(Some(node.start_byte()));
            it.inside(Kind::Function, names, |it| it.visit_children(body));
            it.function = around;
        });
    }

    fn class(&mut self, node: Node<'t>) {
        let types = self.type_names(node);
        self.inside(Kind::Types, types, |it| {
            it.visit_fields(node, &["type_parameters", "superclasses"]);
            if let Some(body) = field(node, "body") {
                it.inside(Kind::Class, BTreeSet::new(), |it| it.class_body(body));
            }
        });
    }

    /// The statements of a class, or of a block in one. What a statement binds is known to the next
    /// ones, and what `for name in NAMES:` binds to those in its block.
    fn class_body(&mut self, block: Node<'t>) {
        let head = block.parent().filter(|it| it.kind() != "class_definition");
        let head = head.map(|it| bound(self.source, it).names);
        let head = head.unwrap_or_default().into_iter();
        let head = head.filter(|(_, places)| places.iter().any(|it| *it < block.start_byte()));
        self.bind(head.map(|(name, _)| name));
        for statement in statements(block) {
            self.visit(statement);
            // In `date: date` the second one is that of the module, and so is it below.
            if !is_only_typed(statement) {
                self.bind(bound(self.source, statement).names.into_keys());
            }
        }
    }

    fn bind<'n>(&mut self, names: impl Iterator<Item = &'n str>) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.names.extend(names.map(String::from));
        }
    }

    /// Whether `name` is one of a function or of a class around.
    pub fn is_hidden(&self, name: &str) -> bool {
        let mut is_in_function = false;
        self.scopes.iter().rev().any(|it| {
            // What a class binds is not known in its functions.
            let is_known = it.kind != Kind::Class || !is_in_function;
            is_in_function |= it.kind == Kind::Function;
            is_known && it.names.contains(name)
        })
    }

    fn name(&mut self, node: Node<'t>, is_called: bool, parts: Vec<String>) {
        let name = self.source.text_of(node);
        if !self.is_hidden(name) {
            self.uses.push(Use {
                name: name.to_string(),
                span: node.byte_range(),
                within: self.function,
                is_type: self.is_type,
                is_quoted: false,
                is_called,
                parts,
            });
        }
    }

    /// `events` of `case events.Created():`.
    fn pattern(&mut self, node: Node<'t>) {
        let whole = node.parent().filter(|it| it.kind() == "dotted_name");
        let parts = whole.into_iter().flat_map(children);
        let parts = parts.filter(|it| it.kind() == "identifier" && *it != node);
        let parts = parts
            .map(|it| self.source.text_of(it).to_string())
            .collect();
        self.name(node, false, parts);
    }
}

/// `a: int`, which gives `a` no value.
pub(super) fn is_only_typed(statement: Node) -> bool {
    let mut inside = children(statement).filter(|it| it.kind() == "assignment");
    inside.any(|it| field(it, "right").is_none())
}

#[cfg(test)]
#[path = "tests/scope.rs"]
mod tests;
