/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Local evidence for Swift instance properties when SourceKit has no cross-file index.
//! Only used for read-only references. Never used to authorize edits.

use std::path::{Component, Path, PathBuf};
use tree_sitter::{Node, Parser, Tree};

pub(super) struct Property {
    owner: String,
    directory: PathBuf,
    target: String,
}

fn parse(text: &str) -> Option<Tree> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_swift::LANGUAGE.into())
        .ok()?;
    parser.parse(text, None)
}

fn field<'a>(node: Node<'_>, key: &str, text: &'a str) -> Option<&'a str> {
    text.get(node.child_by_field_name(key)?.byte_range())
}

fn enclosing<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    std::iter::successors(node.parent(), |n| n.parent()).find(|n| n.kind() == kind)
}

fn typed_member(body: Node<'_>, receiver: &str, owner: &str, text: &str) -> bool {
    let mut cursor = body.walk();
    let mut declarations = body.named_children(&mut cursor).filter(|n| {
        n.kind() == "property_declaration" && field(*n, "name", text) == Some(receiver)
    });
    let Some(member) = declarations.next() else {
        return false;
    };
    if declarations.next().is_some() {
        return false;
    }
    let mut cursor = member.walk();
    member
        .named_children(&mut cursor)
        .any(|n| n.kind() == "type_annotation" && field(n, "name", text) == Some(owner))
}

// A parameter or a local binding can hide the receiver or an implicit property.
// Err on the side of omitting a candidate in ambiguous scopes.
fn hidden(node: Node<'_>, name: &str, text: &str) -> bool {
    for scope in std::iter::successors(node.parent(), |n| n.parent()) {
        if scope.kind() == "class_body" {
            break;
        }
        let mut cursor = scope.walk();
        for binding in scope.named_children(&mut cursor) {
            match binding.kind() {
                "parameter"
                | "lambda_parameter"
                | "lambda_function_type"
                | "lambda_function_type_parameters" => {
                    let mut words = text[binding.byte_range()]
                        .split(|c: char| !c.is_alphanumeric() && c != '_');
                    if words.any(|word| word == name) {
                        return true;
                    }
                }
                "property_declaration"
                    if binding.end_byte() <= node.start_byte()
                        && field(binding, "name", text) == Some(name) =>
                {
                    return true;
                }
                _ => {}
            }
        }
    }
    false
}

impl Property {
    pub(super) fn at(root: &Path, file: &Path, line: u32, col: u32, name: &str) -> Option<Self> {
        let (directory, target) = source_group(root, file)?;
        let text = std::fs::read_to_string(file).ok()?;
        let tree = parse(&text)?;
        let point = line.checked_sub(1)? as usize;
        let row = text.lines().nth(point)?;
        let column = col.checked_sub(1)? as usize;
        let (byte, _) = row.match_indices(name).find(|(at, _)| {
            let start = row[..*at].encode_utf16().count();
            (start..start + name.encode_utf16().count()).contains(&column)
        })?;
        let pos = tree_sitter::Point::new(point, byte);
        let token = tree
            .root_node()
            .named_descendant_for_point_range(pos, pos)?;
        let member = enclosing(token, "property_declaration")?;
        let body = member.parent()?;
        if body.kind() != "class_body"
            || field(member, "name", &text)? != name
            || !member
                .child_by_field_name("name")?
                .byte_range()
                .contains(&token.start_byte())
        {
            return None;
        }
        let class = body.parent()?;
        if class.parent()?.kind() != "source_file" {
            return None;
        }
        let owner = field(class, "name", &text)?.to_owned();
        Some(Self {
            owner,
            directory,
            target,
        })
    }

    pub(super) fn note(&self) -> String {
        format!(
            "(Swift source matches may be incomplete. Build the Xcode target `{}` to index references with SourceKit.)\n",
            self.target
        )
    }

    pub(super) fn matches(
        &self,
        path: &Path,
        text: &str,
        uses: &[(usize, usize, usize)],
    ) -> Vec<(usize, usize)> {
        if !path.starts_with(&self.directory)
            || path.extension().is_none_or(|s| s != "swift")
            || path
                .ancestors()
                .skip(1)
                .take_while(|p| *p != self.directory)
                .any(|p| p.join("Package.swift").exists() || p.join("project.yml").exists())
        {
            return Vec::new();
        }
        let Some(tree) = parse(text) else {
            return Vec::new();
        };
        uses.iter()
            .filter_map(|&(line, col, at)| {
                let token = tree
                    .root_node()
                    .named_descendant_for_byte_range(at, at + 1)?;
                if token.kind() != "simple_identifier" || token.start_byte() != at {
                    return None;
                }
                let member = text.get(token.byte_range())?;
                let body = enclosing(token, "class_body")?;
                let class = body.parent()?;
                if class.parent()?.kind() != "source_file" {
                    return None;
                }
                let same = field(class, "name", text)? == self.owner;
                let parent = token.parent()?;
                let refers = match parent.kind() {
                    "navigation_suffix" => {
                        let navigation = parent.parent()?;
                        let receiver = field(navigation, "target", text)?;
                        if receiver == "self" {
                            same
                        } else {
                            typed_member(body, receiver, &self.owner, text)
                                && !hidden(token, receiver, text)
                        }
                    }
                    "pattern"
                    | "value_argument_label"
                    | "parameter"
                    | "lambda_parameter"
                    | "function_declaration"
                    | "call_expression" => false,
                    _ => same && !hidden(token, member, text),
                };
                refers.then_some((line, col))
            })
            .collect()
    }
}

/// Accept only an unambiguous directory in a block-style XcodeGen sources list.
/// Never walk a path supplied by the spec or follow includes outside the checkout.
fn source_group(root: &Path, file: &Path) -> Option<(PathBuf, String)> {
    let project = file
        .ancestors()
        .skip(1)
        .take_while(|p| p.starts_with(root))
        .find(|p| p.join("project.yml").is_file() || p.join("Package.swift").is_file())?;
    let spec = project.join("project.yml");
    if spec.is_symlink() || spec.metadata().ok()?.len() > 1024 * 1024 {
        return None;
    }
    let spec = std::fs::read_to_string(spec).ok()?;
    let mut targets = false;
    let mut target = None;
    let mut sources = false;
    let mut group = None;
    let mut selected = false;
    for raw in spec.lines() {
        let line = raw.split('#').next()?.trim_end();
        if line.is_empty() {
            continue;
        }
        let key = line.trim_start();
        let depth = line.len() - key.len();
        if depth == 0 {
            targets = key == "targets:";
            target = None;
            sources = false;
        } else if targets && depth == 2 {
            target = key.strip_suffix(':');
            sources = false;
        } else if targets && depth == 4 {
            sources = key == "sources:";
        } else if sources && depth == 6 {
            selected = false;
            let entry = key.strip_prefix("- ")?;
            let path = entry
                .strip_prefix("path: ")
                .unwrap_or(entry)
                .trim_matches(['"', '\'']);
            if !path.is_empty()
                && Path::new(path)
                    .components()
                    .all(|c| matches!(c, Component::Normal(_)))
            {
                let dir = project.join(path);
                if file.starts_with(&dir) && file != dir {
                    if group.is_some() {
                        return None;
                    }
                    group = Some((dir, target?.to_owned()));
                    selected = true;
                }
            }
        } else if sources && selected && depth > 6 {
            return None;
        }
    }
    group
}
