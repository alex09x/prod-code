/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! What two files declare in the same words, each for itself: `type Json = …` and small functions.
//! The item can use that of its new file.

use std::collections::BTreeSet;

use oxc_ast::ast::{Declaration, Expression, Statement};
use oxc_span::GetSpan;

use super::item::used_in;
use super::read::{Source, declaration, is_function, is_type, names_of, range, read};
use super::rewrite::Planner;

/// A declaration that means the same wherever it stands, as far as the names in it do.
#[derive(PartialEq)]
struct Words {
    lines: Vec<String>,
    /// The names of its file that it uses.
    uses: BTreeSet<String>,
}

/// Whether `value` is the same thing each time it is made. An object is another one each time, and so
/// is what a call returns.
fn is_plain(value: &Expression) -> bool {
    match value.get_inner_expression() {
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => true,
        Expression::TemplateLiteral(it) => it.expressions.is_empty(),
        Expression::UnaryExpression(it) => is_plain(&it.argument),
        // One with `g` remembers how far it has come.
        Expression::RegExpLiteral(it) => {
            let flags = it.regex.flags.to_string();
            !flags.contains(['g', 'y'])
        }
        other => other.is_literal(),
    }
}

fn words_of(source: &Source, name: &str) -> Option<Words> {
    let text = source.program.source_text;
    let own = source.program.body.iter();
    let own: Vec<&Statement> = own
        .filter(|it| names_of(it).iter().any(|it| it == name))
        .collect();
    let is_same_anywhere = |it: &&Statement| {
        let is_value = matches!(declaration(it), Some(Declaration::VariableDeclaration(it))
            if it.kind.is_const() && it.declarations.iter().all(|it| it.init.as_ref().is_some_and(is_plain)));
        let is_enum = matches!(declaration(it), Some(Declaration::TSEnumDeclaration(_)));
        names_of(it).len() == 1 && !is_enum && (is_type(it) || is_function(it) || is_value)
    };
    if own.is_empty() || !own.iter().all(is_same_anywhere) {
        return None;
    }
    let mut lines = Vec::new();
    let mut uses = BTreeSet::new();
    for statement in own {
        // Without its `export`.
        let whole = declaration(statement).map_or(statement.span(), |it| it.span());
        let whole = range(whole);
        let mut code = text[whole.clone()].to_string();
        let comments = source.program.comments.iter().map(|it| range(it.span));
        let inside: Vec<_> = comments.filter(|it| whole.contains(&it.start)).collect();
        for comment in inside.into_iter().rev() {
            code.replace_range(comment.start - whole.start..comment.end - whole.start, "");
        }
        let own = code
            .lines()
            .map(|it| it.trim().trim_end_matches(';').to_string());
        lines.extend(own.filter(|it| !it.is_empty()));
        uses.extend(used_in(source, |at| whole.contains(&at), name));
    }
    Some(Words { lines, uses })
}

impl Planner<'_> {
    /// Whether the old file and `text` of the new one declare `name` in the same words, with the same
    /// meaning of each name in them.
    pub fn is_alike(&self, text: &str, name: &str) -> bool {
        self.is_alike_in(text, name, &mut BTreeSet::new())
    }

    fn is_alike_in(&self, text: &str, name: &str, seen: &mut BTreeSet<String>) -> bool {
        if !seen.insert(name.to_string()) {
            return true;
        }
        let here = read(self.text, self.route.old, |source| words_of(source, name));
        let there = read(text, self.route.new, |source| words_of(source, name));
        let (Ok(Some(here)), Ok(Some(there))) = (here, there) else {
            return false;
        };
        let is_same = |it: &String, seen: &mut BTreeSet<String>| {
            self.is_same(it) || self.is_alike_in(text, it, seen)
        };
        here == there && here.uses.iter().all(|it| is_same(it, seen))
    }
}
