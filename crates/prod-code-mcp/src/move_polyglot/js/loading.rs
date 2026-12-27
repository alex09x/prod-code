/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Whether a file does something while it loads, besides declaring what it has.

use oxc_ast::ast::{AssignmentTarget, Expression, Statement};
use oxc_span::GetSpan;

use super::read::{Source, range};

/// Where the first code is that does something while the file loads, and does not only declare
/// something or set up what the file declares.
pub(super) fn acts_at(source: &Source) -> Option<usize> {
    let mut body = source.program.body.iter();
    body.find_map(|it| acting_in(source, it))
}

/// The same within one statement.
pub(super) fn acting_in(source: &Source, statement: &Statement) -> Option<usize> {
    let inside = |it: &Statement| acting_in(source, it);
    match statement {
        Statement::ExpressionStatement(it) => {
            acts(source, &it.expression).then(|| range(it.span).start)
        }
        Statement::IfStatement(it) => {
            // `if (import.meta.main)` is for the program alone.
            let condition = &source.program.source_text[range(it.test.span())];
            let is_main = condition.contains("import.meta");
            let first = inside(&it.consequent).filter(|_| !is_main);
            first.or_else(|| it.alternate.as_ref().and_then(inside))
        }
        Statement::BlockStatement(it) => it.body.iter().find_map(inside),
        Statement::ForStatement(it) => inside(&it.body),
        Statement::ForInStatement(it) => inside(&it.body),
        Statement::ForOfStatement(it) => inside(&it.body),
        Statement::WhileStatement(it) => inside(&it.body),
        Statement::DoWhileStatement(it) => inside(&it.body),
        Statement::LabeledStatement(it) => inside(&it.body),
        Statement::SwitchStatement(it) => {
            let mut inner = it.cases.iter().flat_map(|it| it.consequent.iter());
            inner.find_map(inside)
        }
        Statement::TryStatement(it) => {
            let blocks = [Some(&it.block), it.finalizer.as_ref()];
            let mut inner = blocks.into_iter().flatten().flat_map(|it| it.body.iter());
            inner.find_map(inside)
        }
        _ => None,
    }
}

fn acts(source: &Source, expression: &Expression) -> bool {
    let first = |span| {
        let text = &source.program.source_text[range(span)];
        let end = text.find(|c: char| !(c.is_alphanumeric() || "_$".contains(c)));
        text[..end.unwrap_or(text.len())].to_string()
    };
    match expression.without_parentheses() {
        Expression::CallExpression(it) => first(it.callee.span()) != "Object",
        // `Button.displayName = "Button";`
        Expression::AssignmentExpression(it) => {
            let scoping = source.semantic.scoping();
            let own = scoping.get_root_binding(first(it.left.span()).as_str().into());
            let is_own = own.is_some_and(|it| !scoping.symbol_flags(it).is_import());
            let is_name = matches!(it.left, AssignmentTarget::AssignmentTargetIdentifier(_));
            !(is_own || is_name) || acts(source, &it.right)
        }
        Expression::UnaryExpression(it) => acts(source, &it.argument),
        Expression::Identifier(_)
        | Expression::StaticMemberExpression(_)
        | Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::FunctionExpression(_) => false,
        _ => true,
    }
}
