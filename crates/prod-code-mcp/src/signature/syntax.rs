/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Rust list boundaries from syntax, including commas inside closures and function bounds.

use super::types::Declared;
use ra_ap_syntax::ast::{self, HasArgList, HasName};
use ra_ap_syntax::{AstNode, Edition, SourceFile, SyntaxNode};
use std::ops::Range;

fn tree(text: &str) -> Option<SyntaxNode> {
    for edition in [Edition::CURRENT, Edition::Edition2021] {
        let parsed = SourceFile::parse(text, edition);
        if parsed.errors().is_empty() {
            return Some(parsed.syntax_node());
        }
    }
    None
}

pub(super) fn span(text: &str, at: usize) -> Option<(String, usize, usize)> {
    let tree = SourceFile::parse(text, Edition::Edition2021);
    let root = tree.syntax_node();
    let mut items = root.descendants().filter_map(ast::Fn::cast);
    let found = items.find(|item| {
        item.name()
            .is_some_and(|it| usize::from(it.syntax().text_range().start()) == at)
    })?;
    let list = found.param_list()?;
    let start = list.l_paren_token()?.text_range().end();
    let end = list.r_paren_token()?.text_range().start();
    Some((found.name()?.text().to_string(), start.into(), end.into()))
}

pub(super) fn declared(list: &str) -> Option<(Option<String>, Vec<Declared>)> {
    let source = format!("fn f({list}) {{}}");
    let file = tree(&source)?;
    let params = file.descendants().find_map(ast::ParamList::cast)?;
    let receiver = params.self_param().map(|it| it.to_string());
    let mut declared = Vec::new();
    for param in params.params() {
        let name = match param.pat()? {
            ast::Pat::IdentPat(it) => it.name()?.text().to_string(),
            other => other.to_string(),
        };
        let mut raw = param.to_string();
        let end = usize::from(param.syntax().text_range().end());
        let rest = source[end..].trim_start_matches([' ', '\t']);
        if let Some(after) = rest.strip_prefix(',') {
            let tail = after.trim_start_matches([' ', '\t']);
            if tail.starts_with("//") {
                raw.push(' ');
                raw.push_str(tail.lines().next()?);
            }
        }
        declared.push(Declared { name, raw });
    }
    Some((receiver, declared))
}

pub(super) fn arguments(text: &str, open: usize) -> Option<Vec<Range<usize>>> {
    let end = super::plan::argument_list_end(text, open)?;
    let prefix = "fn f() { f";
    let file = tree(&format!("{prefix}{}; }}", text.get(open..end)?))?;
    let call = file.descendants().find_map(ast::CallExpr::cast)?;
    let list = call.arg_list()?;
    let offset = |pos| open + (usize::from(pos) - prefix.len());
    // Only commas directly in this list are separators. Taking the text between
    // them keeps comments that the parser leaves outside the expression.
    let mut spans = Vec::new();
    let mut start = open + 1;
    for token in list
        .syntax()
        .children_with_tokens()
        .filter_map(|it| it.into_token())
    {
        if !matches!(token.text(), "," | ")") {
            continue;
        }
        let stop = offset(token.text_range().start());
        let raw = text.get(start..stop)?;
        if !super::call_sites::blank_comments(raw)?.trim().is_empty() {
            let begin = stop - raw.trim_start().len();
            spans.push(begin..start + raw.trim_end().len());
        }
        start = stop + 1;
    }
    Some(spans)
}
