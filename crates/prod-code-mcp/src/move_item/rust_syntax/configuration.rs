/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

mod disjunction;

use ra_ap_syntax::{AstNode, AstToken, SyntaxToken, ast};

/// What a `cfg` asks for. Its parts remain opaque but for the systems, and nothing here assumes the
/// features or the target of this computer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Condition {
    #[default]
    True,
    False,
    Atom(String),
    All(Vec<Self>),
    Any(Vec<Self>),
    Not(Box<Self>),
}

impl Condition {
    fn all(parts: Vec<Self>) -> Self {
        if parts.contains(&Self::False) {
            return Self::False;
        }
        let mut all: Vec<Self> = Vec::new();
        for part in parts {
            let inner = match part {
                Self::All(inner) => inner,
                one => vec![one],
            };
            for it in inner {
                if it != Self::True && !all.contains(&it) {
                    all.push(it);
                }
            }
        }
        let parts = all;
        match parts.len() {
            0 => Self::True,
            1 => parts.into_iter().next().unwrap(),
            _ => Self::All(parts),
        }
    }

    fn any(parts: Vec<Self>) -> Self {
        // `feature = "kv"` and `not(feature = "kv")` are all builds.
        let is_met = |it: &Self| parts.contains(&it.clone().not());
        if parts.contains(&Self::True) || parts.iter().any(is_met) {
            return Self::True;
        }
        let mut all: Vec<Self> = Vec::new();
        for part in parts {
            let inner = match part {
                Self::Any(inner) => inner,
                one => vec![one],
            };
            for it in inner {
                if it != Self::False && !all.contains(&it) {
                    all.push(it);
                }
            }
        }
        let parts = all;
        match parts.len() {
            0 => Self::False,
            1 => parts.into_iter().next().unwrap(),
            _ => Self::Any(parts),
        }
    }

    pub fn not(self) -> Self {
        match self {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Not(inner) => *inner,
            other => Self::Not(Box::new(other)),
        }
    }

    /// Whether a build meets it that has what `has` says of the parts. `None` when that does not tell.
    pub fn is_met(&self, has: &dyn Fn(&str) -> Option<bool>) -> Option<bool> {
        let each = |parts: &[Self]| -> Vec<Option<bool>> {
            parts.iter().map(|it| it.is_met(has)).collect()
        };
        match self {
            Self::True => Some(true),
            Self::False => Some(false),
            Self::Atom(atom) => has(atom),
            Self::Not(inner) => inner.is_met(has).map(|it| !it),
            Self::All(parts) => match each(parts) {
                all if all.contains(&Some(false)) => Some(false),
                all if all.contains(&None) => None,
                _ => Some(true),
            },
            Self::Any(parts) => match each(parts) {
                all if all.contains(&Some(true)) => Some(true),
                all if all.contains(&None) => None,
                _ => Some(false),
            },
        }
    }

    /// Whether a line can say it. What a macro such as `cfg_rt!` asks for is unknown.
    pub fn is_plain(&self) -> bool {
        match self {
            Self::Atom(atom) => !atom.contains(super::unwrapped::UNKNOWN),
            Self::Not(inner) => inner.is_plain(),
            Self::All(parts) | Self::Any(parts) => parts.iter().all(Self::is_plain),
            Self::True | Self::False => true,
        }
    }

    /// Whether code under it can be left out of a test build, for another platform or feature say.
    pub fn can_leave_a_test_out(&self) -> bool {
        match self {
            Self::True => false,
            Self::Atom(atom) => atom != "test",
            Self::All(parts) => parts.iter().any(Self::can_leave_a_test_out),
            Self::Any(parts) => parts.iter().all(Self::can_leave_a_test_out),
            Self::False | Self::Not(_) => true,
        }
    }

    /// `unix` for `unix` and `any(unix, windows)`.
    pub fn and(&self, other: &Self) -> Self {
        match (self.implies(other), other.implies(self)) {
            (true, _) => self.clone(),
            (_, true) => other.clone(),
            _ => Self::all(vec![self.clone(), other.clone()]),
        }
    }

    /// Those of the conditions of `other` that do not follow from this.
    pub fn missing(&self, other: &Self) -> Self {
        match other {
            Self::All(parts) => {
                let parts = parts.iter().filter(|it| !self.implies(it));
                Self::all(parts.cloned().collect())
            }
            _ => other.clone(),
        }
    }

    /// Whether each build that meets this one meets the other one too.
    pub fn implies(&self, destination: &Self) -> bool {
        self.contains(destination) || super::truth::follows(self, destination).is_some_and(|it| it)
    }

    /// The same by the look of the two, however many parts they have.
    fn contains(&self, destination: &Self) -> bool {
        self == destination
            || *self == Self::False
            || *destination == Self::True
            || match (self, destination) {
                (_, Self::All(parts)) => parts.iter().all(|p| self.contains(p)),
                (Self::Any(parts), _) => parts.iter().all(|p| p.contains(destination)),
                (Self::All(parts), _) => parts.iter().any(|p| p.contains(destination)),
                (_, Self::Any(parts)) => parts.iter().any(|p| self.contains(p)),
                _ => false,
            }
    }

    /// The same with `other` in the place of a part.
    pub fn with(&self, atom: &str, other: &Self) -> Self {
        let each = |parts: &[Self]| parts.iter().map(|it| it.with(atom, other)).collect();
        match self {
            Self::Atom(it) if it == atom => other.clone(),
            Self::Not(inner) => inner.with(atom, other).not(),
            Self::All(parts) => Self::all(each(parts)),
            Self::Any(parts) => Self::any(each(parts)),
            it => it.clone(),
        }
    }

    /// Its parts, such as `unix` and `feature="std"`.
    pub fn atoms(&self, all: &mut std::collections::BTreeSet<String>) {
        match self {
            Self::Atom(atom) => drop(all.insert(atom.clone())),
            Self::Not(inner) => inner.atoms(all),
            Self::All(parts) | Self::Any(parts) => parts.iter().for_each(|it| it.atoms(all)),
            Self::True | Self::False => {}
        }
    }
}

/// As it is written in a `cfg`.
impl std::fmt::Display for Condition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let list = |parts: &[Self]| {
            let parts: Vec<String> = parts.iter().map(Self::to_string).collect();
            parts.join(", ")
        };
        match self {
            Self::True => write!(f, "all()"),
            Self::False => write!(f, "any()"),
            Self::Atom(atom) => {
                let atom = atom.replace('=', " = ");
                write!(f, "{}", atom.replace(super::unwrapped::UNKNOWN, "!"))
            }
            Self::All(parts) => write!(f, "all({})", list(parts)),
            Self::Any(parts) => write!(f, "any({})", list(parts)),
            Self::Not(inner) => write!(f, "not({inner})"),
        }
    }
}

fn tokens(attr: &ast::Attr) -> Vec<SyntaxToken> {
    let tokens: Vec<_> = attr
        .syntax()
        .descendants_with_tokens()
        .filter_map(|n| n.into_token())
        .filter(|t| !t.kind().is_trivia())
        .collect();
    // Use the complete attribute's lexer tokens, including the outer cfg_attr arguments.
    // The pinned syntax represents meta arguments structurally; its first TokenTree may
    // instead be the nested predicate's `all()` or a macro in the attribute value.
    let start = tokens
        .iter()
        .position(|t| t.text() == "[")
        .map_or(0, |n| n + 1);
    let end = tokens
        .iter()
        .rposition(|t| t.text() == "]")
        .unwrap_or(tokens.len());
    tokens[start..end].to_vec()
}

fn arguments(tokens: &[SyntaxToken]) -> Option<&[SyntaxToken]> {
    (tokens.get(1)?.text() == "(" && tokens.last()?.text() == ")")
        .then(|| &tokens[2..tokens.len() - 1])
}

fn segments(tokens: &[SyntaxToken]) -> Vec<&[SyntaxToken]> {
    let mut depth = 0;
    let mut start = 0;
    let mut out = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        match token.text() {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            "," if depth == 0 => {
                out.push(&tokens[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    if start < tokens.len() {
        out.push(&tokens[start..]);
    }
    out
}

fn predicate(tokens: &[SyntaxToken]) -> Condition {
    if let Some(args) = arguments(tokens) {
        let parts = segments(args)
            .into_iter()
            .map(predicate)
            .collect::<Vec<_>>();
        match tokens[0].text() {
            "all" => return Condition::all(parts),
            "any" => return Condition::any(parts),
            "not" if parts.len() == 1 => return parts.into_iter().next().unwrap().not(),
            _ => {}
        }
    }
    Condition::Atom(tokens.iter().map(|t| t.text()).collect())
}

#[derive(Default)]
pub(super) struct Metadata {
    pub path: Option<String>,
    pub alternatives: Vec<String>,
    pub unresolved: bool,
    pub condition: Condition,
    pub literals: Vec<std::ops::Range<usize>>,
}

impl Metadata {
    fn scan(&mut self, meta: &[SyntaxToken], when: Condition) {
        if when == Condition::False || meta.is_empty() {
            return;
        }
        match meta[0].text() {
            "path" => {
                let literal = (meta.len() == 3 && meta[1].text() == "=")
                    .then(|| ast::String::cast(meta[2].clone()))
                    .flatten()
                    .and_then(|s| s.value().ok().map(|s| s.into_owned()));
                if let Some(path) = literal {
                    if when == Condition::True {
                        let span = meta[2].text_range();
                        self.literals
                            .push(usize::from(span.start())..usize::from(span.end()));
                    }
                    if when == Condition::True && self.path.is_none() {
                        self.path = Some(path);
                    } else if self.path.as_ref() != Some(&path) {
                        self.alternatives.push(path);
                    }
                } else {
                    self.unresolved = true;
                }
            }
            "cfg" => {
                if let Some(args) = arguments(meta) {
                    self.condition = self
                        .condition
                        .and(&Condition::any(vec![when.not(), predicate(args)]));
                } else {
                    self.unresolved = true;
                }
            }
            "cfg_attr" => {
                if let Some(args) = arguments(meta) {
                    let parts = segments(args);
                    if let Some((cfg, attrs)) = parts.split_first() {
                        let when = when.and(&predicate(cfg));
                        for attr in attrs {
                            self.scan(attr, when.clone());
                        }
                    }
                } else {
                    self.unresolved = true;
                }
            }
            _ => {}
        }
    }
}

pub(super) fn metadata(attrs: impl Iterator<Item = ast::Attr>) -> Metadata {
    let mut result = Metadata::default();
    for attr in attrs {
        result.scan(&tokens(&attr), Condition::True);
    }
    result
}

pub(super) fn module(module: &ast::Module) -> Metadata {
    metadata(
        module
            .syntax()
            .children()
            .filter_map(ast::Attr::cast)
            .chain(
                module
                    .item_list()
                    .into_iter()
                    .flat_map(|list| list.syntax().children().filter_map(ast::Attr::cast)),
            ),
    )
}

/// What the code at `at` in `text` is compiled under: the `cfg`s of its item and of all around it.
pub(crate) fn condition_at(text: &str, at: usize, edition: ra_ap_syntax::Edition) -> Condition {
    let tree = super::parse(text, edition);
    let token = tree
        .syntax()
        .token_at_offset((at as u32).into())
        .right_biased();
    let around = token.into_iter().flat_map(|token| token.parent_ancestors());
    around.fold(Condition::default(), |condition, node| {
        condition.and(&metadata(node.children().filter_map(ast::Attr::cast)).condition)
    })
}

pub(crate) fn active_path_literals(attr: ast::Attr) -> Vec<std::ops::Range<usize>> {
    metadata(std::iter::once(attr)).literals
}

/// The conditions that a file or a module in braces has in itself.
pub(super) fn inner(node: &ra_ap_syntax::SyntaxNode) -> Condition {
    metadata(node.children().filter_map(ast::Attr::cast)).condition
}
