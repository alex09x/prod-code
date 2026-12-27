/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The names in what a macro gets. That is code in most cases: `vec![a, b]`, `assert!(a > b)`.

use super::names::{Role, Walker};
use super::tokens::{captured, conditional, declared, imports, paths, split, tokens};
use super::walk::is_type;
use crate::move_item::world::{MACRO, TYPE, VALUE, scopes};
use ra_ap_syntax::{AstNode, Edition, SourceFile, SyntaxKind, SyntaxNode, SyntaxToken, T, ast};
use std::ops::Range;

/// The macros that everybody has, and that only use what they get.
const KNOWN: &[&str] = &[
    "assert",
    "assert_eq",
    "assert_matches",
    "assert_ne",
    "dbg",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_matches",
    "debug_assert_ne",
    "eprint",
    "eprintln",
    "format",
    "format_args",
    "matches",
    "panic",
    "print",
    "println",
    "thread_local",
    "todo",
    "try",
    "unimplemented",
    "unreachable",
    "vec",
    "write",
    "writeln",
];

/// Some code with `text` in it. `None` when it is no code at that place.
fn parsed((before, behind): (&str, &str), text: &str) -> Option<SyntaxNode> {
    let whole = format!("{before}{text}{behind}");
    let parse = SourceFile::parse(&whole, Edition::CURRENT);
    let is_code = parse.errors().is_empty();
    is_code.then(|| parse.tree().syntax().clone())
}

const LIST: (&str, &str) = ("fn f() { [", "]; }");
const BLOCK: (&str, &str) = ("fn f() {", "}");
const ARM: (&str, &str) = ("fn f() { match () {", " => (), } }");

/// `size` and the value of `size = 3`.
fn assignment(argument: &SyntaxNode) -> Option<(String, SyntaxNode)> {
    let both = ast::BinExpr::cast(argument.clone())?;
    let is_plain = both.op_token().is_some_and(|it| it.kind() == T![=]);
    let ast::Expr::PathExpr(name) = both.lhs().filter(|_| is_plain)? else {
        return None;
    };
    let name = name.path()?;
    let is_alone = name.qualifier().is_none();
    let name = name.segment()?.name_ref().filter(|_| is_alone)?;
    Some((name.text().to_string(), both.rhs()?.syntax().clone()))
}

impl Walker<'_> {
    /// The names in the tokens that the macro `called` gets.
    pub(super) fn call(&mut self, called: &str, tree: Option<&ast::TokenTree>) {
        // This one makes a text of the names, whatever they are.
        let Some(tree) = tree.filter(|_| called != "stringify") else {
            return;
        };
        let is_unsure = self.is_unsure;
        self.is_unsure |= !KNOWN.contains(&called);
        self.within(|this| {
            if !this.code(called, tree) {
                let brought = brought(tree.syntax()).into_iter();
                brought.for_each(|it| this.declare(it, u8::MAX));
                this.names_in(&without_imports(tokens(tree.syntax())));
            }
        });
        self.is_unsure = is_unsure;
    }

    /// Reads `tree` as code. False when it is something else, or has imports, which bring names to
    /// whoever knows where.
    fn code(&mut self, called: &str, tree: &ast::TokenTree) -> bool {
        let all = tokens(tree.syntax());
        let [_, inside @ .., _] = all.as_slice() else {
            return true;
        };
        if inside.iter().any(|it| it.kind() == T![use]) {
            return false;
        }
        let whole = tree.syntax().text().to_string();
        let first = usize::from(tree.syntax().text_range().start());
        // The tokens with all that stands between them, and their place in the text around.
        let text = |part: &[SyntaxToken]| {
            let start = part.first().map_or(0, |it| it.text_range().start().into());
            let end = part.last().map_or(start, |it| it.text_range().end().into());
            (start, whole[start - first..end - first].to_string())
        };
        if inside.is_empty() {
            return true;
        }
        let mut parts = split(inside);
        let is_matching = called.ends_with("matches") && parts.len() > 1;
        if !is_matching {
            return self.list(&text(inside)) || self.statements(&text(inside));
        }
        let pattern = text(parts.remove(1));
        let Some(arm) = parsed(ARM, &pattern.1) else {
            return false;
        };
        let arm = arm.descendants().find_map(ast::MatchArm::cast);
        self.shifted((pattern.0, ARM.0.len()), |this| {
            arm.iter().for_each(|it| this.visit(it.syntax()));
        });
        let rest = parts.into_iter().filter(|it| !it.is_empty());
        rest.map(text).all(|it| self.list(&it))
    }

    /// Goes through a text at `start` that has been read behind the first `before` letters of another
    /// one.
    fn shifted(&mut self, (start, before): (usize, usize), inner: impl FnOnce(&mut Self)) {
        let known = self.shift;
        self.shift += start as isize - before as isize;
        inner(self);
        self.shift = known;
    }

    /// `"{size} of {}", all, size = 3`
    fn list(&mut self, (start, text): &(usize, String)) -> bool {
        let list = parsed(LIST, text);
        let list = list.and_then(|it| it.descendants().find_map(ast::ArrayExpr::cast));
        let Some(list) = list else { return false };
        let arguments: Vec<SyntaxNode> = list.syntax().children().collect();
        let own: Vec<String> = arguments
            .iter()
            .filter_map(|it| Some(assignment(it)?.0))
            .collect();
        self.shifted((*start, LIST.0.len()), |this| {
            for argument in arguments {
                let value = assignment(&argument).map(|(_, value)| value);
                this.visit(&value.unwrap_or_else(|| argument.clone()));
                let tokens = argument.children_with_tokens();
                let tokens = tokens.filter_map(|it| it.into_token());
                for it in tokens.filter(|it| it.kind() == SyntaxKind::STRING) {
                    this.captures(&it, &own);
                }
            }
        });
        true
    }

    fn statements(&mut self, (start, text): &(usize, String)) -> bool {
        let block = parsed(BLOCK, text);
        let block = block.and_then(|it| it.descendants().find_map(ast::StmtList::cast));
        let Some(block) = block else { return false };
        self.shifted((*start, BLOCK.0.len()), |this| this.visit(block.syntax()));
        true
    }

    /// The names that a text of `format!` has, besides those of its other arguments.
    fn captures(&mut self, text: &SyntaxToken, own: &[String]) {
        for (name, at) in captured(text.text()) {
            let at = usize::from(text.text_range().start()) + at;
            if !own.contains(&name) {
                self.add((vec![name], vec![at]), false, (VALUE, Role::Text));
            }
        }
    }

    /// The names in tokens that are no code.
    fn names_in(&mut self, tokens: &[SyntaxToken]) {
        let declared = declared(tokens);
        let conditional = conditional(tokens);
        let known = self.conditions.len();
        for path in paths(tokens).into_iter().filter(|it| !it.is_of_macro) {
            if path.parts.len() == 1 && declared.contains(&path.start) {
                continue;
            }
            self.conditions.truncate(known);
            self.under(&conditional, path.start);
            let is_macro = tokens.get(path.end).is_some_and(|it| it.kind() == T![!])
                && tokens
                    .get(path.end + 1)
                    .is_some_and(|it| [T!['('], T!['['], T!['{']].contains(&it.kind()));
            if is_macro {
                let last = path.places.last().map(|it| self.at(*it));
                self.found.calls.extend(last);
            }
            let kinds = match path.parts.len() {
                1 if is_macro => MACRO,
                1 => TYPE | VALUE,
                _ => TYPE,
            };
            if let [.., of, last] = path.parts.as_slice()
                && !is_macro
                && is_type(of)
            {
                self.member(last.clone(), path.places[path.places.len() - 1]);
            }
            let how = (kinds, Role::Tokens);
            self.add((path.parts, path.places), path.is_global, how);
        }
        self.conditions.truncate(known);
        for (index, name) in tokens.iter().enumerate().skip(1) {
            let kind = |at: usize| tokens.get(at).map(|it| it.kind());
            let is_behind = kind(index - 1) == Some(T![.]);
            let is_name = matches!(name.kind(), T![ident] | SyntaxKind::INT_NUMBER);
            if !is_behind || !is_name {
                continue;
            }
            match kind(index + 1) {
                Some(T!['('] | T![:]) => {
                    self.under(&conditional, index);
                    self.member(name.text().to_string(), name.text_range().start().into());
                    self.conditions.truncate(known);
                }
                _ => drop(self.found.fields.insert(name.text().to_string())),
            }
        }
        for text in tokens.iter().filter(|it| it.kind() == SyntaxKind::STRING) {
            self.captures(text, &[]);
        }
    }

    /// Takes the conditions of the token at `index` in.
    fn under(&mut self, conditional: &[(Range<usize>, Vec<String>)], index: usize) {
        let own = conditional.iter().filter(|(span, _)| span.contains(&index));
        let own = own.flat_map(|(_, it)| it.iter().cloned());
        self.conditions.extend(own);
    }

    /// The names in what the rules of a macro write, `(..) => { .. };`.
    pub(super) fn rules(&mut self, tree: &ast::TokenTree) {
        let is_unsure = std::mem::replace(&mut self.is_unsure, true);
        let rules = tree.syntax().children().filter_map(ast::TokenTree::cast);
        for (_, written) in rules.enumerate().filter(|(at, _)| at % 2 == 1) {
            self.names_in(&without_imports(tokens(written.syntax())));
        }
        self.is_unsure = is_unsure;
    }
}

/// The names that the imports in what a macro gets bring.
fn brought(tree: &SyntaxNode) -> Vec<String> {
    let all = imports(tree).into_iter().flat_map(|(_, statement)| {
        let read = scopes(&statement, &[], Edition::CURRENT);
        read.into_iter().flat_map(|it| it.uses)
    });
    all.filter_map(|it| it.local).collect()
}

/// `tokens` without those of the imports in them, which bring names and use none.
fn without_imports(tokens: Vec<SyntaxToken>) -> Vec<SyntaxToken> {
    let mut is_import = false;
    let is_other = |it: &SyntaxToken| {
        is_import |= it.kind() == T![use];
        let is_other = !is_import;
        is_import &= it.kind() != T![;];
        is_other
    };
    tokens.into_iter().filter(is_other).collect()
}
