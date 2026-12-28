/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The private fields of a struct that code uses, as far as its syntax tells.

use super::{Fields, plain};
use crate::move_item::callers::occurrences::{Wanted, occurrences};
use crate::move_item::needs::{Names, names as names_in};
use crate::move_item::rust_syntax::{range, unwrapped};
use crate::move_item::world::{Place, World, is_condition, module_at};
use ra_ap_syntax::ast::{self, HasName};
use ra_ap_syntax::{AstNode, SyntaxNode, SyntaxToken};
use std::collections::BTreeSet;

/// The struct or union in its new place.
pub(super) struct Struct<'s> {
    pub name: &'s str,
    /// Its private fields.
    pub private: &'s Fields,
    /// What the world after the move calls it.
    pub keys: BTreeSet<String>,
}

/// What a file has of the private fields.
#[derive(Debug, Default)]
pub(super) struct Uses {
    /// Those that it uses for sure, and those that it seems to use in code for other builds.
    pub fields: Fields,
    pub guessed: Fields,
    /// Only the compiler can tell of some place in the code of this build.
    pub is_open: bool,
}

/// How sure it is that a place uses a field of the struct.
#[derive(Clone, Copy, PartialEq)]
enum Sign {
    Sure,
    Guess,
}

/// The fields that the file with these `modules` uses.
pub(super) fn used(world: &World, modules: &[Place], of: &Struct) -> Uses {
    let mut uses = Uses::default();
    let Some(top) = modules.first() else {
        return uses;
    };
    let (text, edition) = (&top.file.text, top.file.edition);
    let is_wanted = |body: &Names| body.fields.iter().any(|it| of.private.contains(&plain(it)));
    let macros = world.macros_with(top.krate(), is_wanted);
    let mut names = of.private.iter().chain(&macros);
    if !names.any(|it| text.contains(it.as_str())) && !text.contains(of.name) {
        return uses;
    }
    let view = unwrapped(text, edition);
    let wanted = Wanted {
        name: of.name,
        is_constant: true,
        functions: Vec::new(),
        keys: of.keys.clone(),
    };
    let places = occurrences(world, (text, modules), &wanted).0;
    let places: BTreeSet<usize> = places.into_iter().map(|it| it.at).collect();
    let file = File {
        of,
        places: &places,
    };
    let is_unseen = world.conditions_of(top).iter().any(is_for_others);
    let is_conditional = |node: &SyntaxNode| {
        let at = usize::from(node.text_range().start());
        let mut around = node.ancestors().flat_map(|it| {
            let attributes = it.children().filter_map(ast::Attr::cast);
            attributes.map(|it| it.syntax().text().to_string())
        });
        is_unseen
            || world
                .told(top.krate(), view.conditions_at(at))
                .iter()
                .any(is_for_others)
            || around.any(|it| is_for_others(&it))
    };
    let mut add =
        |sign: Sign, node: &SyntaxNode, fields: &mut dyn Iterator<Item = String>| match sign {
            Sign::Sure => uses.fields.extend(fields),
            Sign::Guess if is_conditional(node) => uses.guessed.extend(fields),
            Sign::Guess => uses.is_open = true,
        };
    for part in view.tree.syntax().descendants_with_tokens() {
        let node = match part {
            ra_ap_syntax::NodeOrToken::Node(it) => it,
            ra_ap_syntax::NodeOrToken::Token(it) => {
                let name = plain(it.text());
                let sign = of.private.contains(&name).then(|| file.field(&it));
                if let Some((sign, node)) = sign.flatten().zip(it.parent()) {
                    add(sign, &node, &mut std::iter::once(name));
                }
                continue;
            }
        };
        if let Some(sign) = file.whole(&node) {
            add(sign, &node, &mut of.private.iter().cloned());
        }
        // `number!(shop)` reads what the macro does.
        let call = ast::MacroCall::cast(node.clone()).filter(|_| !macros.is_empty());
        let name = call.and_then(|it| it.path()?.segment()?.name_ref());
        if name.is_some_and(|it| macros.contains(it.text())) {
            let own = names_in(&node, &|_| false);
            let at = usize::from(node.text_range().start());
            let place = module_at(modules, at).unwrap_or(top);
            let written = world.in_macros(place, &own).into_iter();
            let fields = written.flat_map(|it| it.fields).map(|it| plain(&it));
            let fields: Fields = fields.filter(|it| of.private.contains(it)).collect();
            if !fields.is_empty() {
                add(Sign::Guess, &node, &mut fields.into_iter());
            }
        }
    }
    uses
}

/// The type that a parameter or a `let` says the variable `value` has.
fn declared(value: &ast::Expr) -> Option<ast::Path> {
    let ast::Expr::PathExpr(it) = value else {
        return None;
    };
    let name = it.path()?.as_single_name_ref()?.text().to_string();
    let is_it = |it: Option<ast::Pat>| match it {
        Some(ast::Pat::IdentPat(it)) => it.name().is_some_and(|it| it.text() == name),
        _ => false,
    };
    let around = value.syntax().ancestors().find_map(ast::Fn::cast)?;
    let parameters = around.param_list().into_iter().flat_map(|it| it.params());
    let parameters = parameters.filter(|it| is_it(it.pat())).map(|it| it.ty());
    let variables = around.syntax().descendants().filter_map(ast::LetStmt::cast);
    let variables = variables.filter(|it| is_it(it.pat())).map(|it| it.ty());
    let all: Vec<Option<ast::Type>> = parameters.chain(variables).collect();
    let [Some(of)] = all.as_slice() else {
        return None;
    };
    let mut of = of.clone();
    while let ast::Type::RefType(it) = of {
        of = it.ty()?;
    }
    match of {
        ast::Type::PathType(it) => it.path(),
        _ => None,
    }
}

fn is_for_others(condition: &String) -> bool {
    is_condition(condition) && condition != "#[cfg(test)]"
}

struct File<'f> {
    of: &'f Struct<'f>,
    /// Where it names the struct.
    places: &'f BTreeSet<usize>,
}

impl File<'_> {
    /// Whether the path is the struct.
    fn names(&self, path: Option<ast::Path>) -> Option<Sign> {
        let name = path?.segment()?.name_ref()?;
        if name.text() == "Self" {
            let around = name.syntax().ancestors().find_map(ast::Impl::cast)?;
            return self.names(match around.self_ty()? {
                ast::Type::PathType(it) => it.path(),
                _ => None,
            });
        }
        let is_it = self.places.contains(&range(name.syntax()).start);
        match (is_it, name.text() == self.of.name) {
            (true, _) => Some(Sign::Sure),
            // Nobody here knows what it is, or it is another one.
            (false, true) => Some(Sign::Guess),
            _ => None,
        }
    }

    /// Whether the token is a field of the struct.
    fn field(&self, token: &SyntaxToken) -> Option<Sign> {
        let around: Vec<SyntaxNode> = token.parent_ancestors().take(6).collect();
        for node in &around {
            if let Some(it) = ast::FieldExpr::cast(node.clone()) {
                if it.syntax().text_range().end() != token.text_range().end() {
                    return None;
                }
                let value = it.expr()?;
                let is_self = value.syntax().text() == "self";
                if !is_self {
                    // `lock: &Lock` is no value of the struct.
                    let of = declared(&value);
                    let is_other = of.is_some_and(|it| self.names(Some(it)).is_none());
                    return (!is_other).then_some(Sign::Guess);
                }
                let of = it.syntax().ancestors().find_map(ast::Impl::cast)?;
                return self.names(match of.self_ty()? {
                    ast::Type::PathType(it) => it.path(),
                    _ => None,
                });
            }
            if let Some(it) = ast::RecordExprField::cast(node.clone()) {
                let of = it.syntax().ancestors().find_map(ast::RecordExpr::cast);
                return self.names(of.and_then(|it| it.path()));
            }
            if let Some(it) = ast::RecordPatField::cast(node.clone()) {
                let of = it.syntax().ancestors().find_map(ast::RecordPat::cast);
                return self.names(of.and_then(|it| it.path()));
            }
        }
        // `a.size` in what a macro gets
        let is_in_tokens = around
            .first()
            .is_some_and(|it| ast::TokenTree::can_cast(it.kind()));
        let is_behind = is_in_tokens && token.prev_token().is_some_and(|it| it.text() == ".");
        is_behind.then_some(Sign::Guess)
    }

    /// Whether the code has to have all fields: `Shop(1)`, `let Shop(size) = shop;` and
    /// `Shop { size: 1, ..other }`.
    fn whole(&self, node: &SyntaxNode) -> Option<Sign> {
        if let Some(it) = ast::RecordExpr::cast(node.clone()) {
            let list = it.record_expr_field_list()?;
            list.spread()?;
            return self.names(it.path());
        }
        let is_tuple = self
            .of
            .private
            .iter()
            .any(|it| it.starts_with(char::is_numeric));
        if !is_tuple {
            return None;
        }
        if let Some(it) = ast::TupleStructPat::cast(node.clone()) {
            return self.names(it.path());
        }
        if let Some(it) = ast::PathExpr::cast(node.clone()) {
            return self.names(it.path());
        }
        // `Shop(1)` in what a macro gets
        let tree = ast::TokenTree::cast(node.clone())?;
        let name = tree.syntax().prev_sibling_or_token()?.into_token()?;
        let is_call = tree.l_paren_token().is_some() && name.text() == self.of.name;
        is_call.then_some(Sign::Guess)
    }
}
