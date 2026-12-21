/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Built-in grammars are available offline. Other native grammars live only in the helper.
use super::{helper::Helper, names};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use tree_sitter::{Language, Node, Parser};
use tree_sitter_language_pack::detect_language_from_path;

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Parsed {
    pub names: Vec<String>,
    pub references: Vec<String>,
    pub fallback: bool,
}

fn language(path: &str) -> Option<Language> {
    Some(match path.rsplit('.').next()? {
        "rs" => tree_sitter_rust::LANGUAGE.into(),
        "swift" => tree_sitter_swift::LANGUAGE.into(),
        "go" => tree_sitter_go::LANGUAGE.into(),
        "py" | "pyi" | "pyw" => tree_sitter_python::LANGUAGE.into(),
        "ts" | "cts" | "mts" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        "tsx" => tree_sitter_typescript::LANGUAGE_TSX.into(),
        "js" | "mjs" | "jsx" | "cjs" => tree_sitter_javascript::LANGUAGE.into(),
        "java" => tree_sitter_java::LANGUAGE.into(),
        "c" | "h" => tree_sitter_c::LANGUAGE.into(),
        "cpp" | "cxx" | "cc" | "hpp" | "hxx" | "hh" => tree_sitter_cpp::LANGUAGE.into(),
        _ => return None,
    })
}

fn definition<'a>(node: Node<'a>, text: &str) -> Option<Node<'a>> {
    let k = node.kind();
    let declaration = k.ends_with("_declaration")
        || k.ends_with("_definition")
        || k.ends_with("_item")
        || matches!(
            k,
            "type_spec"
                | "class"
                | "module"
                | "method"
                | "function"
                | "interface"
                | "object"
                | "method_signature"
                | "singleton_method"
                | "function_signature"
                | "variable_declarator"
                | "property_signature"
                | "assignment"
                | "function_statement"
                | "function_declarator"
                | "method_declarator"
                | "short_var_declaration"
        );
    if !declaration {
        return names::extra(node, text);
    }
    if let Some(mut name) = ["name", "declarator", "left", "pattern"]
        .iter()
        .find_map(|s| node.child_by_field_name(s))
    {
        for _ in 0..5 {
            let Some(child) = name
                .child_by_field_name("declarator")
                .or_else(|| name.child_by_field_name("name"))
            else {
                break;
            };
            name = child;
        }
        return Some(name);
    }
    names::extra(node, text)
}

pub(super) fn parse(parser: &mut Parser, lang: &Language, text: &str) -> Option<Parsed> {
    parser.set_language(lang).ok()?;
    let tree = names::timed(parser, text)?;
    let mut stack = vec![tree.root_node()];
    let mut refs = HashSet::new();
    let mut defs = Vec::new();
    while let Some(n) = stack.pop() {
        if defs.len() < 400
            && let Some(name) = definition(n, text)
        {
            let s = &text[name.byte_range()];
            if !s.is_empty() && s.len() < 128 && !s.contains('\n') {
                defs.push(s.to_owned());
            }
        }
        if refs.len() < 2048
            && (n.kind().ends_with("identifier")
                || matches!(
                    n.kind(),
                    "constant" | "name" | "variable_name" | "property_name"
                ))
            && (4..128).contains(&n.byte_range().len())
        {
            refs.insert(&text[n.byte_range()]);
        }
        let mut cursor = n.walk();
        stack.extend(n.named_children(&mut cursor));
    }
    Some(Parsed {
        names: defs,
        references: refs.into_iter().map(str::to_owned).collect(),
        fallback: false,
    })
}

pub(super) struct Analyzer {
    parser: Parser,
    helper: Helper,
}
impl Analyzer {
    pub fn new() -> Self {
        Self {
            parser: Parser::new(),
            helper: Helper::new(),
        }
    }
    pub fn analyze(&mut self, path: &str, text: &str) -> Parsed {
        if text.len() > 200_000 {
            return Parsed {
                fallback: true,
                ..Default::default()
            };
        }
        let result = if let Some(lang) = language(path) {
            parse(&mut self.parser, &lang, text)
        } else if let Some(name) = detect_language_from_path(path) {
            self.helper.request(name, text)
        } else {
            None
        };
        result.unwrap_or_else(|| Parsed {
            fallback: true,
            ..Default::default()
        })
    }
}

/// A rare identifier mention is evidence for a link, not compiler resolution.
/// Limit fan-out for common names before forming any pairs.
pub(super) fn edges(parsed: &[&Parsed]) -> Vec<Vec<(usize, f64)>> {
    let mut defs = BTreeMap::<&str, Vec<usize>>::new();
    let mut refs = HashMap::<&str, Vec<usize>>::new();
    for (i, p) in parsed.iter().enumerate() {
        for name in &p.names {
            let row = defs.entry(name).or_default();
            if row.len() <= 4 && row.last() != Some(&i) {
                row.push(i)
            }
        }
        for name in &p.references {
            let row = refs.entry(name).or_default();
            if row.len() <= 40 {
                row.push(i)
            }
        }
    }
    let mut adj = vec![HashMap::<usize, f64>::new(); parsed.len()];
    for (name, from) in defs {
        let Some(to) = refs.get(name) else { continue };
        if from.len() > 4 || to.len() > 40 {
            continue;
        }
        let weight = 1. / (from.len() * to.len()) as f64;
        for i in from {
            for &j in to {
                if i != j {
                    *adj[i].entry(j).or_default() += weight;
                    *adj[j].entry(i).or_default() += weight;
                }
            }
        }
    }
    adj.into_iter().map(|v| v.into_iter().collect()).collect()
}
