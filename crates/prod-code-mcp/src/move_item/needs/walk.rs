/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Goes through the syntax of an item, with what each part of it declares for the others.

use super::known::is_of_language;
use super::names::{Role, Walker};
use crate::move_item::rust_syntax::range;
use crate::move_item::world::{MACRO, TYPE, VALUE, parts};
use ra_ap_syntax::ast::{self, HasLoopBody, HasName};
use ra_ap_syntax::{AstNode, SyntaxKind, SyntaxNode};

fn syntax<T: AstNode>(part: Option<T>) -> Option<SyntaxNode> {
    part.map(|it| it.syntax().clone())
}

impl Walker<'_> {
    pub(super) fn inside(&mut self, node: &SyntaxNode) {
        for child in node.children() {
            self.visit(&child);
        }
    }

    fn each(&mut self, nodes: impl IntoIterator<Item = Option<SyntaxNode>>) {
        for node in nodes.into_iter().flatten() {
            self.visit(&node);
        }
    }

    /// The names in `node`, whose conditions are known already.
    pub(super) fn enter(&mut self, node: &SyntaxNode) {
        if let Some(it) = ast::Path::cast(node.clone()) {
            return self.path(&it, kinds_of(node));
        }
        if let Some(it) = ast::Attr::cast(node.clone()) {
            return self.attribute(&it);
        }
        if let Some(it) = ast::MacroCall::cast(node.clone()) {
            let name = it.path().and_then(|it| parts(&it).0.pop());
            let name = name.unwrap_or_default();
            if let Some(path) = it.path() {
                self.path(&path, MACRO);
                let last = places_of(&path).pop().map(|it| self.at(it));
                self.found.calls.extend(last);
                // It calls that of `fmt::Write` or `io::Write`.
                if matches!(name.as_str(), "write" | "writeln") {
                    self.member("write_fmt".to_string(), range(path.syntax()).start);
                }
            }
            return self.call(&name, it.token_tree().as_ref());
        }
        if let Some(it) = ast::StmtList::cast(node.clone()) {
            return self.within(|this| this.block(&it));
        }
        if let Some(it) = ast::LetStmt::cast(node.clone()) {
            self.each([
                syntax(it.ty()),
                syntax(it.initializer()),
                syntax(it.let_else()),
            ]);
            return self.pattern(it.pat());
        }
        if let Some(it) = ast::LetExpr::cast(node.clone()) {
            self.each([syntax(it.expr())]);
            return self.pattern(it.pat());
        }
        if let Some(it) = ast::IfExpr::cast(node.clone()) {
            self.within(|this| this.each([syntax(it.condition()), syntax(it.then_branch())]));
            return self.each([match it.else_branch() {
                Some(ast::ElseBranch::Block(it)) => syntax(Some(it)),
                Some(ast::ElseBranch::IfExpr(it)) => syntax(Some(it)),
                None => None,
            }]);
        }
        if let Some(it) = ast::ForExpr::cast(node.clone()) {
            self.each([syntax(it.iterable())]);
            return self.within(|this| {
                this.pattern(it.pat());
                this.each([syntax(it.loop_body())]);
            });
        }
        if let Some(it) = ast::MatchArm::cast(node.clone()) {
            return self.within(|this| {
                this.pattern(it.pat());
                this.each([syntax(it.guard()), syntax(it.expr())]);
            });
        }
        if ast::Pat::can_cast(node.kind()) {
            return self.pattern(ast::Pat::cast(node.clone()));
        }
        if let Some(it) = ast::MethodCallExpr::cast(node.clone())
            && let Some(name) = it.name_ref()
        {
            self.member(name.text().to_string(), range(name.syntax()).start);
        }
        if let Some(it) = ast::UseTree::cast(node.clone()) {
            return self.import(&it, (&[], &[]), false);
        }
        if let Some(it) = ast::MacroRules::cast(node.clone()) {
            // What stands in one of the file is of whoever calls it. Here that is the item itself.
            let is_inner = node
                .parent()
                .is_some_and(|it| it.kind() == SyntaxKind::STMT_LIST);
            if let Some(it) = it.token_tree().filter(|_| is_inner) {
                self.within(|this| this.rules(&it));
            }
            return;
        }
        if ast::MacroDef::can_cast(node.kind()) || ast::Visibility::can_cast(node.kind()) {
            return;
        }
        // A module does not see the names around it.
        if let Some(it) = ast::Module::cast(node.clone()) {
            let locals = std::mem::take(&mut self.locals);
            let stars = std::mem::take(&mut self.stars);
            let conditions = std::mem::take(&mut self.conditions);
            self.depth += usize::from(it.item_list().is_some());
            self.inside(node);
            self.depth -= usize::from(it.item_list().is_some());
            (self.locals, self.stars, self.conditions) = (locals, stars, conditions);
            return;
        }
        let has_names = ast::Fn::can_cast(node.kind())
            || ast::ClosureExpr::can_cast(node.kind())
            || ast::WhileExpr::can_cast(node.kind())
            || ast::Item::can_cast(node.kind());
        match has_names {
            true => self.within(|this| this.declaration(node)),
            false => self.inside(node),
        }
    }

    /// An item, a function or a closure, with its parameters for all that is in it.
    fn declaration(&mut self, node: &SyntaxNode) {
        let list = node.children().find_map(ast::GenericParamList::cast);
        for it in list.iter().flat_map(|it| it.generic_params()) {
            let (name, kinds) = match it {
                ast::GenericParam::TypeParam(it) => (it.name(), TYPE),
                ast::GenericParam::ConstParam(it) => (it.name(), VALUE),
                ast::GenericParam::LifetimeParam(_) => continue,
            };
            if let Some(name) = name {
                self.declare(name.text().to_string(), kinds);
            }
        }
        let parameters = node.children().find_map(ast::ParamList::cast);
        let rest = node
            .children()
            .filter(|it| !ast::ParamList::can_cast(it.kind()));
        let rest: Vec<SyntaxNode> = rest.collect();
        let is_body = |it: &SyntaxNode| ast::Expr::can_cast(it.kind());
        for it in rest.iter().filter(|it| !is_body(it)) {
            self.visit(it);
        }
        for it in parameters.iter().flat_map(|it| it.params()) {
            if let Some(it) = it.ty() {
                self.visit(it.syntax());
            }
        }
        for it in parameters.iter().flat_map(|it| it.params()) {
            self.pattern(it.pat());
        }
        for it in rest.iter().filter(|it| is_body(it)) {
            self.visit(it);
        }
    }

    /// The paths of an import in a block.
    fn import(
        &mut self,
        tree: &ast::UseTree,
        (above, places): (&[String], &[usize]),
        is_global: bool,
    ) {
        let (own, starts) = tree.path().map_or_else(Default::default, |it| parts(&it));
        let own_places = tree.path().map(|it| places_of(&it)).unwrap_or_default();
        let places = [places, own_places.as_slice()].concat();
        let whole = [above, own.as_slice()].concat();
        let is_global = is_global || (above.is_empty() && starts);
        if let Some(list) = tree.use_tree_list() {
            for it in list.use_trees() {
                self.import(&it, (&whole, &places), is_global);
            }
            return;
        }
        // A star is no way to its own statement.
        let statement = tree.syntax().ancestors().find_map(ast::Use::cast);
        let end = statement.map(|it| self.at(range(it.syntax()).end));
        let stars = self.stars.clone();
        let all = &self.found.stars;
        self.stars.retain(|it| Some(all[*it].end) != end);
        // `cast` of `use shop::cast::*;` is the module, also beside a function of the name.
        let last = if tree.star_token().is_some() {
            TYPE
        } else {
            u8::MAX
        };
        match whole.len() {
            0 => {}
            // It is not what the block has by this very import.
            1 => {
                let locals = std::mem::take(&mut self.locals);
                self.add((whole, places), is_global, (last, Role::Import));
                self.locals = locals;
            }
            _ => self.add((whole, places), is_global, (last, Role::Import)),
        }
        self.stars = stars;
    }

    fn path(&mut self, path: &ast::Path, kinds: u8) {
        let (parts, is_global) = parts(path);
        // `u16::from_str` and `<u16 as FromStr>::from_str`
        let last = path.segment().and_then(|it| it.name_ref());
        let of = path.qualifier().and_then(|it| it.segment());
        let of = of.is_some_and(|it| {
            let name = it.name_ref().map(|it| it.text().to_string());
            name.is_none_or(|it| is_type(&it))
        });
        if let Some(last) = last.filter(|_| of && kinds == VALUE) {
            self.member(last.text().to_string(), range(last.syntax()).start);
        }
        let is_called = || {
            let around = path.syntax().parent().and_then(|it| it.parent());
            parts.len() > 1 && around.is_some_and(|it| ast::CallExpr::can_cast(it.kind()))
        };
        let kinds = match kinds {
            // A macro can get a type by its name alone.
            VALUE if self.is_unsure && !is_called() => TYPE | VALUE,
            kinds => kinds,
        };
        // `<Item as Take>::take` starts with a type.
        let places = places_of(path);
        if places.len() == parts.len() && !parts.is_empty() {
            self.add((parts, places), is_global, (kinds, Role::Plain));
        }
        // `Vec<Item>`, and `<Item as Take>::take`.
        for segment in path.segments() {
            for it in segment.syntax().children() {
                if !ast::NameRef::can_cast(it.kind()) {
                    self.visit(&it);
                }
            }
        }
    }

    /// Declares the variables of a pattern.
    fn pattern(&mut self, pattern: Option<ast::Pat>) {
        let Some(pattern) = pattern else { return };
        let ast::Pat::IdentPat(it) = &pattern else {
            return self.inside(pattern.syntax());
        };
        let Some(name) = it.name() else { return };
        let text = name.text().to_string();
        let is_variable =
            it.pat().is_some() || it.ref_token().is_some() || it.mut_token().is_some();
        let parent = it.syntax().parent();
        let is_field = parent.is_some_and(|it| {
            ast::RecordPatField::cast(it).is_some_and(|it| it.name_ref().is_none())
        });
        let is_constant = !is_variable && !is_field && (self.is_constant)(&text);
        let mut locals = self.locals.iter().rev();
        let own = locals.find(|it| it.name == text && it.kinds & VALUE != 0);
        // An import in the block brings a constant, or it does not count as one here.
        let is_own = own.is_some_and(|it| it.import.is_none());
        if is_constant && !is_own {
            let at = range(name.syntax()).start;
            return self.add((vec![text], vec![at]), false, (VALUE, Role::Pattern));
        }
        self.declare(text, VALUE);
        self.pattern(it.pat());
    }
}

/// The places of the names in `path`. One that starts with a type has fewer than it has parts.
fn places_of(path: &ast::Path) -> Vec<usize> {
    let is_typed = path
        .first_segment()
        .is_some_and(|it| it.type_anchor().is_some());
    let names = path.segments().filter_map(|it| it.name_ref());
    let places = names.map(|it| range(it.syntax()).start);
    places.skip(usize::from(is_typed)).collect()
}

/// Whether a path behind the name leads to something of a type: `Shop::open`, `u16::from_str`.
pub(super) fn is_type(name: &str) -> bool {
    name.starts_with(char::is_uppercase) || is_of_language(name)
}

/// The kinds of names that the path at `node` can be, when it has one part.
fn kinds_of(node: &SyntaxNode) -> u8 {
    let Some(parent) = node.parent() else {
        return u8::MAX;
    };
    let is_argument = || {
        let around = parent.parent();
        around.is_some_and(|it| ast::TypeArg::can_cast(it.kind()))
    };
    match parent.kind() {
        it if ast::PathExpr::can_cast(it) || ast::PathPat::can_cast(it) => VALUE,
        it if ast::TupleStructPat::can_cast(it) => VALUE,
        it if ast::MacroCall::can_cast(it) => MACRO,
        // `Buf<SIZE>` can have a constant there.
        it if ast::PathType::can_cast(it) && is_argument() => TYPE | VALUE,
        _ => TYPE,
    }
}
