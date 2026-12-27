/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A Rust function with another return type: the type itself and every value that it returns.

use crate::move_item::rust_syntax::{parse, range};
use ra_ap_syntax::{AstNode, Edition, ast, ast::HasName};

/// Whether `exit` returns from the function with this `body`, and from no closure, `async` block or
/// function inside it.
fn leaves(exit: &ast::ReturnExpr, body: &ast::BlockExpr) -> bool {
    let mut around = exit.syntax().ancestors().skip(1);
    let inner = around.find(|node| {
        let block = ast::BlockExpr::cast(node.clone());
        ast::ClosureExpr::can_cast(node.kind())
            || ast::Fn::can_cast(node.kind())
            || block.is_some_and(|it| it.async_token().is_some() || it.const_token().is_some())
    });
    inner.is_some_and(|node| {
        let function = ast::Fn::cast(node).and_then(|function| function.body());
        function.is_some_and(|its| its.syntax() == body.syntax())
    })
}

/// Whether nothing comes behind `value`, such as a `panic!()`: it fits any type as it is.
fn never_returns(value: &ast::Expr) -> bool {
    match value {
        ast::Expr::ReturnExpr(_) => true,
        ast::Expr::MacroExpr(it) => {
            let path = it.macro_call().and_then(|call| call.path());
            let name = path.map(|path| path.syntax().text().to_string());
            let ends = ["panic", "todo", "unimplemented", "unreachable"];
            name.is_some_and(|name| ends.contains(&name.as_str()))
        }
        _ => false,
    }
}

/// `text` with the function whose name is at `at` returning the type `now`, each value that it
/// returns between `open` and `close`, and a `?` at each of the places `propagated` inside it.
/// `None` when there is no such function with a type and a body.
pub(super) fn wrapped(
    text: &str,
    at: usize,
    now: &str,
    (open, close): (&str, &str),
    propagated: &[usize],
) -> Option<String> {
    let file = parse(text, Edition::CURRENT);
    let mut functions = file.syntax().descendants().filter_map(ast::Fn::cast);
    let function = functions.find(|function| {
        let name = function.name();
        name.is_some_and(|name| range(name.syntax()).start == at)
    })?;
    let body = function.body()?;
    let was = function.ret_type()?.ty()?;
    let question = propagated.iter().map(|at| (*at, "?".to_string()));
    let mut added: Vec<(usize, String)> = question.collect();
    let mut around = |value: &ast::Expr| {
        let value = range(value.syntax());
        added.push((value.start, open.to_string()));
        added.push((value.end, close.to_string()));
    };
    let exits = body
        .syntax()
        .descendants()
        .filter_map(ast::ReturnExpr::cast);
    let mut empty = Vec::new();
    for exit in exits.filter(|exit| leaves(exit, &body)) {
        match exit.expr() {
            Some(value) => around(&value),
            None => empty.push((range(exit.syntax()).end, format!(" {open}(){close}"))),
        }
    }
    let last = body.tail_expr();
    let is_nothing = was.syntax().text() == "()";
    match &last {
        Some(value) if !never_returns(value) => around(value),
        None if is_nothing => {
            let brace = body.stmt_list()?.r_curly_token()?;
            let end = usize::from(brace.text_range().start());
            let line = text[..end].rfind('\n').map_or(0, |at| at + 1);
            let indent = &text[line..end];
            let value = if indent.trim().is_empty() {
                format!("    {open}(){close}\n{indent}")
            } else if indent.ends_with(' ') {
                format!("{open}(){close} ")
            } else {
                format!(" {open}(){close} ")
            };
            empty.push((end, value));
        }
        _ => {}
    }
    added.extend(empty);
    // Behind the type nothing is in front of it, and what ends at a place comes before what starts there.
    added.sort_by_key(|(at, _)| *at);
    let mut out = text.to_string();
    for (at, part) in added.into_iter().rev() {
        out.insert_str(at, &part);
    }
    out.replace_range(range(was.syntax()), now);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first function of `text` with a `Result<u8, E>` in place of its type.
    fn result(text: &str) -> String {
        let at = text.find("fn ").unwrap() + 3;
        let calls = text
            .match_indices("f(a - 1)")
            .map(|(at, call)| at + call.len());
        let calls: Vec<usize> = calls.collect();
        wrapped(text, at, "Result<u8, E>", ("Ok(", ")"), &calls).unwrap()
    }

    #[test]
    fn every_value_that_a_function_returns_is_wrapped() {
        assert_eq!(
            result(
                "fn f(a: u8) -> u8 {\n    if a == 0 {\n        return 1;\n    }\n    a // the rest\n}\n"
            ),
            "fn f(a: u8) -> Result<u8, E> {\n    if a == 0 {\n        return Ok(1);\n    }\n    Ok(a) // the rest\n}\n"
        );
        assert_eq!(
            result(
                "fn f(a: u8) -> u8 { if a == 0 { 1 } else { return match a { 1 => return 2, _ => 3 } } }\n"
            ),
            "fn f(a: u8) -> Result<u8, E> { Ok(if a == 0 { 1 } else { return Ok(match a { 1 => return Ok(2), _ => 3 }) }) }\n"
        );
        assert_eq!(
            result("fn f(a: u8) -> u8 { if a > 9 { return f(a - 1) } f(a - 1) }\n"),
            "fn f(a: u8) -> Result<u8, E> { if a > 9 { return Ok(f(a - 1)?) } Ok(f(a - 1)?) }\n"
        );
        // A brace in a character, and what returns from somewhere else.
        assert_eq!(
            result(
                "fn f() -> u8 {\n    let c = '{';\n    let g = |x: u8| { return x; };\n    fn h() -> u8 { return 4 }\n    g(h()) + c as u8\n}\n"
            ),
            "fn f() -> Result<u8, E> {\n    let c = '{';\n    let g = |x: u8| { return x; };\n    fn h() -> u8 { return 4 }\n    Ok(g(h()) + c as u8)\n}\n"
        );
    }

    #[test]
    fn a_function_without_a_value_gets_one_at_its_end() {
        assert_eq!(
            result("fn f(a: bool) -> () {\n    if a {\n        return;\n    }\n    go();\n}\n"),
            "fn f(a: bool) -> Result<u8, E> {\n    if a {\n        return Ok(());\n    }\n    go();\n    Ok(())\n}\n"
        );
        assert_eq!(
            result("fn f() -> () { go(); }\n"),
            "fn f() -> Result<u8, E> { go(); Ok(()) }\n"
        );
        for ends in ["{ todo!() }", "{ return 1; }", "{ loop { go() } }"] {
            let after = result(&format!("fn f() -> u8 {ends}\n"));
            let after = after
                .trim_start_matches("fn f() -> Result<u8, E> ")
                .trim_end();
            assert!(!after.contains("())"), "{after}");
        }
        assert_eq!(
            result("fn f() -> u8 { todo!() }"),
            "fn f() -> Result<u8, E> { todo!() }"
        );
        assert_eq!(wrapped("fn f();", 3, "T", ("(", ")"), &[]), None);
    }
}
