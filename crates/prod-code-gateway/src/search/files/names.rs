// prod-code — Time-limited syntax parsing and grammar-specific names
// Copyright (c) 2026 Alexander Panasenko
// Contact: alex@prod.codes
// Author: https://prod.codes/about/
// Project: https://github.com/alex09x/prod-code
// SPDX-License-Identifier: MIT OR Apache-2.0
use std::{
    ops::ControlFlow,
    time::{Duration, Instant},
};
use tree_sitter::{Node, ParseOptions, ParseState, Parser, Tree};
pub fn timed(parser: &mut Parser, text: &str) -> Option<Tree> {
    let start = Instant::now();
    let mut stop = |_: &ParseState| {
        if start.elapsed() > Duration::from_millis(250) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let options = ParseOptions::new().progress_callback(&mut stop);
    let mut input =
        |offset: usize, _: tree_sitter::Point| text.as_bytes().get(offset..).unwrap_or(&[]);
    let result = parser.parse_with_options(&mut input, None, Some(options));
    if result.is_none() {
        parser.reset();
    }
    result
}
fn ident(n: Node<'_>) -> Option<Node<'_>> {
    if n.kind().ends_with("identifier")
        || matches!(
            n.kind(),
            "bareword"
                | "value_name"
                | "name"
                | "constant"
                | "bare_key"
                | "number"
                | "type_name"
                | "tag_name"
        )
    {
        return Some(n);
    }
    for j in 0..n.named_child_count() {
        let c = n.named_child(j as u32)?;
        if c.kind().ends_with("identifier")
            || matches!(c.kind(), "name" | "value_name" | "tag_name")
        {
            return Some(c);
        }
    }
    None
}
pub fn extra<'a>(n: Node<'a>, text: &str) -> Option<Node<'a>> {
    match n.kind() {
        "function_declaration"
        | "class_declaration"
        | "class_interface"
        | "method_declaration"
        | "property_declaration" => ident(n),
        "subroutine_declaration_statement" => n.child_by_field_name("name"),
        "let_binding" => n.child_by_field_name("pattern"),
        "function_definition" if n.named_child(0)?.kind() == "signature" => {
            ident(n.named_child(0)?.named_child(0)?)
        }
        "binary_operator" if n.child_by_field_name("rhs")?.kind() == "function_definition" => {
            n.child_by_field_name("lhs")
        }
        "call" => {
            let op = &text[n.child_by_field_name("target")?.byte_range()];
            if !matches!(op, "def" | "defp" | "defmodule" | "defmacro") {
                return None;
            }
            let head = n.named_child(1)?.named_child(0)?;
            Some(head.child_by_field_name("target").unwrap_or(head))
        }
        "pair" | "block_mapping_pair" => {
            let key = n.child_by_field_name("key").or_else(|| n.named_child(0))?;
            if key.kind() == "string" {
                key.named_child(0)
            } else {
                Some(key)
            }
        }
        "atx_heading" => n.child_by_field_name("heading_content"),
        "create_table" | "create_view" | "create_function" => {
            for i in 0..n.named_child_count() {
                let c = n.named_child(i as u32)?;
                if c.kind() == "object_reference" {
                    return c.child_by_field_name("name");
                }
            }
            None
        }
        "start_tag" | "self_closing_tag" => ident(n),
        _ => None,
    }
}
