/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The existing refactorings as edits of a change set. The engine runs as its own tool does,
//! with the same checks, and its edit is taken instead of written.

use super::placed::{Placed, Servers};
use super::spans::Span;
use super::{Change, paths};
use crate::refactor::MultiOp;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// `{"op":"refactor","tool":"code_rename","args":{...}}`, with the arguments of the tool.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Refactoring {
    #[serde(rename = "op")]
    _op: RefactorOp,
    pub tool: RefactorTool,
    pub args: Map<String, Value>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RefactorOp {
    Refactor,
}

#[derive(Clone, Copy, Debug, Deserialize)]
pub(super) enum RefactorTool {
    #[serde(rename = "code_rename")]
    Rename,
    #[serde(rename = "code_change_signature")]
    ChangeSignature,
    #[serde(rename = "code_move")]
    Move,
    #[serde(rename = "code_safe_delete")]
    SafeDelete,
}

impl RefactorTool {
    fn name(self) -> &'static str {
        match self {
            Self::Rename => "code_rename",
            Self::ChangeSignature => "code_change_signature",
            Self::Move => "code_move",
            Self::SafeDelete => "code_safe_delete",
        }
    }
}

pub(super) struct Outcome {
    pub placed: Vec<Placed>,
    /// What the engine said against its own edit, which `force` let through.
    pub warning: Option<String>,
}

pub(super) async fn run(servers: &Servers<'_>, root: &Path, edit: &Refactoring) -> Result<Outcome> {
    let tool = edit.tool.name();
    for owned in ["workspace", "apply"] {
        ensure!(
            !edit.args.contains_key(owned),
            "`{owned}` is set by the workflow; leave it out of the arguments of {tool}"
        );
    }
    let mut args = Value::Object(edit.args.clone());
    if matches!(
        edit.tool,
        RefactorTool::ChangeSignature | RefactorTool::Move
    ) {
        args["apply"] = json!(true);
    }
    let call = super::super::tool_call(servers.placement, servers.remote, root, tool, args);
    let (outcome, edits) = super::super::on_own_stack(crate::refactor::capturing(call)).await?;
    let outcome = outcome.with_context(|| tool.to_string())?;
    let text = super::super::result_text(outcome.content);
    let [edit] = &edits[..] else {
        bail!("{tool} proposed no edit: {text}");
    };
    Ok(Outcome {
        placed: placed(root, edit).with_context(|| tool.to_string())?,
        warning: outcome
            .is_error
            .then(|| format!("{tool}: {}", text.chars().take(2000).collect::<String>())),
    })
}

/// A `WorkspaceEdit` as changes of files.
pub(super) fn placed(root: &Path, edit: &Value) -> Result<Vec<Placed>> {
    let roots = [root.to_path_buf()];
    let mut came_from: BTreeMap<String, String> = BTreeMap::new();
    let mut gone = BTreeSet::new();
    for op in crate::refactor::multi_operations(&roots, edit)? {
        match op {
            MultiOp::Rename {
                from_rel, to_rel, ..
            } => {
                ensure!(
                    !root.join(&from_rel).is_dir(),
                    "the refactoring moves the directory {from_rel}, which a preview cannot show"
                );
                let first = came_from
                    .remove(&from_rel)
                    .unwrap_or_else(|| from_rel.clone());
                came_from.insert(to_rel, first);
            }
            MultiOp::Delete { rel, .. } => {
                ensure!(
                    !root.join(&rel).is_dir(),
                    "the refactoring deletes the directory {rel}, which a preview cannot show"
                );
                gone.insert(rel);
            }
            MultiOp::Text { .. } | MultiOp::Create { .. } => {}
        }
    }
    let (texts, _) = crate::refactor::planned_texts(root, edit)?;
    let mut out = Vec::new();
    for (absolute, text) in texts {
        let rel = absolute
            .strip_prefix(root)
            .ok()
            .and_then(Path::to_str)
            .context("the refactoring edits a file outside the checkout")?
            .to_string();
        gone.remove(&rel);
        let from = came_from.get(&rel).cloned();
        if from.is_none() && !root.join(&rel).exists() {
            out.push(Placed::Create { path: rel, text });
            continue;
        }
        let file = Change::existing(root, from.as_deref().unwrap_or(&rel))?;
        let base_sha256 = file.base_sha256().unwrap_or_default();
        let spans = between(file.text()?, &text);
        match from {
            Some(path) => out.push(Placed::Move {
                path,
                to: rel,
                base_sha256,
                spans,
            }),
            None if spans.is_empty() => {}
            None => out.push(Placed::Spans {
                path: file.path,
                base_sha256,
                spans,
            }),
        }
    }
    for path in gone {
        let bytes = paths::read(&paths::existing(root, &path)?.1, &path)?;
        out.push(Placed::Delete {
            base_sha256: paths::sha256_hex(&bytes),
            path,
        });
    }
    ensure!(!out.is_empty(), "the refactoring changes nothing");
    Ok(out)
}

/// The places in which two texts differ: a line that only changed as the piece of it that did, so
/// that another edit can have the rest of the line, and other runs of lines whole.
pub(super) fn between(before: &str, after: &str) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    let mut at = 0;
    let mut open = false;
    for change in similar::TextDiff::from_lines(before, after).iter_all_changes() {
        let text = change.value();
        if change.tag() == similar::ChangeTag::Equal {
            at += text.len();
            open = false;
            continue;
        }
        if !open {
            spans.push(Span {
                start: at,
                end: at,
                text: String::new(),
            });
            open = true;
        }
        let span = spans.last_mut().expect("a run is open");
        if change.tag() == similar::ChangeTag::Delete {
            at += text.len();
            span.end = at;
        } else {
            span.text.push_str(text);
        }
    }
    spans
        .into_iter()
        .flat_map(|span| within_lines(before, span))
        .collect()
}

fn within_lines(before: &str, span: Span) -> Vec<Span> {
    let old: Vec<_> = before[span.start..span.end].split_inclusive('\n').collect();
    let new: Vec<_> = span.text.split_inclusive('\n').collect();
    if old.len() != new.len() {
        return vec![span];
    }
    let mut at = span.start;
    let mut pieces = Vec::new();
    for (old, new) in old.into_iter().zip(new) {
        let same = |pairs: &mut dyn Iterator<Item = (char, char)>| -> usize {
            pairs
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| a.len_utf8())
                .sum()
        };
        let head = same(&mut old.chars().zip(new.chars()));
        let tail = same(&mut old[head..].chars().rev().zip(new[head..].chars().rev()));
        pieces.push(Span {
            start: at + head,
            end: at + old.len() - tail,
            text: new[head..new.len() - tail].to_string(),
        });
        at += old.len();
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_line_is_reduced_to_what_changed_in_it() {
        let pieces = |before: &str, after: &str| {
            let spans = between(before, after);
            let mut text = before.to_string();
            for span in spans.iter().rev() {
                text.replace_range(span.start..span.end, &span.text);
            }
            assert_eq!(text, after);
            spans
                .iter()
                .map(|span| (before[span.start..span.end].to_string(), span.text.clone()))
                .collect::<Vec<_>>()
        };
        let pair = |old: &str, new: &str| (old.to_string(), new.to_string());
        assert_eq!(
            pieces(
                "fn old() {\n  1\n}\nold() + old()",
                "fn new() {\n  1\n}\nnew() + new()"
            ),
            [pair("old", "new"), pair("old() + old", "new() + new")]
        );
        // The same letters on both sides of the change belong to one of them only.
        assert_eq!(pieces("aa\n", "a\n"), [pair("a", "")]);
        assert_eq!(pieces("é1\n", "è1\n"), [pair("é", "è")]);
        assert_eq!(pieces("a\nb\n", "a\nx\ny\nb\n"), [pair("", "x\ny\n")]);
        assert_eq!(pieces("a\nb\nc\n", "a\nc\n"), [pair("b\n", "")]);
    }
}
