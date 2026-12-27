/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Puts imports into the text of a file.

use super::Wanted;
use crate::move_item::preamble::preamble_end;
use crate::move_item::rust_syntax::{
    Condition, behind_comments, behind_remark, condition_of, line_start, parse, range, unwrapped,
    without_mark,
};
use crate::move_item::world::{Place, Use, attributes, is_condition};
use ra_ap_syntax::ast::{self, HasAttrs, HasVisibility};
use ra_ap_syntax::{AstNode, Edition};

/// An import as it stands in a file, with its conditions above it.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::move_item) struct Line {
    pub conditions: Vec<String>,
    /// `use crate::a::{one, two};`
    pub text: String,
}

/// The lines for `imports`, which come from the module `old`. Those of one statement there stay
/// together, and so do those of one module.
pub(in crate::move_item) fn lines(old: &Place, imports: &[Wanted]) -> Vec<Line> {
    let uses = &old.scope().uses;
    // The import in the old file, when the new one can have it as it stands there.
    let as_written = |it: &Wanted| {
        let import = it.from.map(|it| &uses[it])?;
        let start = if import.is_global { "::" } else { "" };
        let path = format!("{start}{}", import.parts.join("::"));
        let is_same = match &import.local {
            Some(local) => it.path == path || it.path == format!("{path} as {local}"),
            None => it.path == format!("{path}::*"),
        };
        is_same.then_some(import)
    };
    let module = |it: &Wanted| it.path.rsplit_once("::").map(|(it, _)| it.to_string());
    let mut lines: Vec<Line> = Vec::new();
    let mut done: Vec<usize> = Vec::new();
    for (index, wanted) in imports.iter().enumerate() {
        if done.contains(&index) {
            continue;
        }
        let import = as_written(wanted);
        let same = imports.iter().enumerate().skip(index).filter(|(_, it)| {
            let is_near = match (import, as_written(it)) {
                (Some(one), Some(other)) => one.span == other.span,
                (None, None) => module(wanted) == module(it) && module(it).is_some(),
                _ => false,
            };
            is_near && it.conditions == wanted.conditions
        });
        let same: Vec<(usize, &Wanted)> = same.collect();
        done.extend(same.iter().map(|(index, _)| *index));
        let text = match import {
            Some(import) => {
                let uses: Vec<&Use> = same.iter().filter_map(|(_, it)| as_written(it)).collect();
                narrowed(&old.file.text[import.word..import.span.end], &uses)
            }
            None if same.len() == 1 => format!("use {};", wanted.path),
            None => {
                let module = module(wanted).unwrap_or_default();
                let names = same.iter().map(|(_, it)| &it.path[module.len() + 2..]);
                format!(
                    "use {module}::{{{}}};",
                    names.collect::<Vec<_>>().join(", ")
                )
            }
        };
        // The compiler tells whether one for this build needs them.
        let levels = import.filter(|_| !wanted.conditions.is_empty());
        let levels = levels.map_or(&[][..], |it| it.attributes.as_slice());
        let conditions = wanted.conditions.iter().chain(lint_levels(levels));
        lines.push(Line {
            conditions: conditions.cloned().collect(),
            text,
        });
    }
    lines
}

/// `#[allow(deprecated)]` and such of an import.
pub(in crate::move_item) fn lint_levels(attributes: &[String]) -> impl Iterator<Item = &String> {
    let words = ["allow", "expect", "warn", "deny", "forbid"];
    attributes.iter().filter(move |it| {
        let name = it.trim_start_matches(['#', '[', ' ']);
        let end = name
            .find(|it: char| !it.is_alphanumeric())
            .unwrap_or(name.len());
        words.contains(&&name[..end])
    })
}

/// The import `whole` with nothing but the `uses` of it.
fn narrowed(whole: &str, uses: &[&Use]) -> String {
    let above = whole.split('{').next().unwrap_or_default();
    let above = above.trim_start_matches("use").trim();
    let names = |uses: &Use, from: usize| {
        let last = uses.parts.last();
        let path = uses.parts[from.min(uses.parts.len())..].join("::");
        let path = if path.is_empty() {
            "self".to_string()
        } else {
            path
        };
        match &uses.local {
            None if path == "self" => "*".to_string(),
            None => format!("{path}::*"),
            Some(other) if Some(other) != last => format!("{path} as {other}"),
            Some(_) => path,
        }
    };
    if let [one] = uses {
        let start = if one.is_global { "::" } else { "" };
        return format!("use {start}{};", names(one, 0));
    }
    let of_all = above.split("::").filter(|it| !it.trim().is_empty()).count();
    // `use crate::{tz::{Offset, Dst}, util};` without `util` is `use crate::tz::{Offset, Dst};`.
    let modules = uses.iter().map(|it| {
        let count = it.parts.len() - usize::from(it.local.is_some());
        &it.parts[..count]
    });
    let common = modules.reduce(|one, other| {
        let same = one.iter().zip(other).take_while(|(a, b)| a == b);
        &one[..same.count()]
    });
    let common = common.unwrap_or_default();
    let (above, of_all) = match common.len() > of_all {
        true => {
            let start = if uses[0].is_global { "::" } else { "" };
            (format!("{start}{}::", common.join("::")), common.len())
        }
        false => (above.to_string(), of_all),
    };
    let names: Vec<String> = uses.iter().map(|it| names(it, of_all)).collect();
    format!("use {above}{{{}}};", names.join(", "))
}

/// `text` with the line below the statement in a block that ends at `end`.
pub(in crate::move_item) fn with_line_behind(text: &str, end: usize, line: &Line) -> String {
    let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let start = line_start(text, end);
    let own = &text[start..end];
    let indent = &own[..own.len() - own.trim_start().len()];
    let conditions = line.conditions.iter();
    let conditions = conditions.map(|it| format!("{ending}{indent}{it}"));
    let whole = format!(
        "{}{ending}{indent}{}",
        conditions.collect::<String>(),
        line.text
    );
    let mut out = text.to_string();
    out.insert_str(behind_remark(text, end), &whole);
    out
}

/// `text` with those of the `lines` in the import that is there for other builds: one of `unix` and one
/// for `not(unix)` are one without a condition. Gives the other lines as well.
fn with_joined(text: &str, body: usize, lines: &[Line], edition: Edition) -> (String, Vec<Line>) {
    let (mut out, mut left) = (text.to_string(), Vec::new());
    for line in lines {
        // The one that is there can have a comment for its builds.
        let own = Some(&line.conditions).filter(|it| !it.is_empty() && out.contains(&line.text));
        let joined = own.and_then(|conditions| {
            let tree = parse(&out, edition);
            let mut uses = tree.syntax().descendants().filter_map(ast::Use::cast);
            uses.find_map(|it| {
                let span = range(it.syntax());
                let list = it.syntax().ancestors().find_map(ast::ItemList::cast);
                let is_near = list.map_or(0, |it| range(it.syntax()).start) == body;
                let there = attributes(&it);
                let start = usize::from(it.use_token()?.text_range().start());
                let is_it =
                    is_near && it.visibility().is_none() && out[start..span.end] == line.text;
                let is_plain = !there.is_empty() && there.iter().all(|it| is_condition(it));
                let all = condition_of(&there).or(&condition_of(conditions));
                let first = it.attrs().next().filter(|_| is_it && is_plain)?;
                (all == Condition::True).then_some(range(first.syntax()).start..start)
            })
        });
        match joined {
            Some(attributes) => out.replace_range(attributes, ""),
            None => left.push(line.clone()),
        }
    }
    (out, left)
}

/// `text` with the lines behind the imports that it has.
pub(in crate::move_item) fn with_lines(text: &str, lines: &[Line], edition: Edition) -> String {
    with_lines_in(text, 0, lines, edition)
}

/// The same for the module whose body starts at `body`.
pub(in crate::move_item) fn with_lines_in(
    text: &str,
    body: usize,
    lines: &[Line],
    edition: Edition,
) -> String {
    let (joined, lines) = with_joined(text, body, lines, edition);
    let (text, lines) = (joined.as_str(), lines.as_slice());
    if lines.is_empty() {
        return joined;
    }
    let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let plain = without_mark(text);
    if body == 0 && !plain.is_empty() && plain.trim().is_empty() {
        // Nothing but blank lines, which nobody wants above the first import.
        let lines = with_lines_in(&text[..text.len() - plain.len()], 0, lines, edition);
        return lines.replace('\n', ending);
    }
    // What stands in `cfg_if!` is no place for others.
    let tree = match body {
        0 => parse(text, edition),
        _ => unwrapped(text, edition).tree,
    };
    let mut lists = tree.syntax().descendants().filter_map(ast::ItemList::cast);
    let list = match body {
        0 => None,
        _ => lists.find(|it| range(it.syntax()).start == body),
    };
    let node = list.map_or(tree.syntax().clone(), |it| it.syntax().clone());
    let items = || node.children().filter_map(ast::Item::cast);
    let first = items().next().map(|it| range(it.syntax()).start);
    let last = items().filter(|it| matches!(it, ast::Item::Use(_))).last();
    let last = last.map(|it| behind_comments(it.syntax())..range(it.syntax()).end);
    let near = last.as_ref().map(|it| it.start).or(first).unwrap_or(body);
    let indent = &text[line_start(text, near)..near];
    let indent = match indent.trim() {
        "" if body == 0 || near > body => indent.to_string(),
        _ => "    ".to_string(),
    };
    let whole = lines.iter().map(|it| {
        let conditions = it.conditions.iter();
        let conditions = conditions.map(|it| format!("{indent}{it}{ending}"));
        format!("{}{indent}{}", conditions.collect::<String>(), it.text)
    });
    let whole = whole.collect::<Vec<_>>().join(ending);
    let mut out = text.to_string();
    match last {
        Some(last) => {
            let at = behind_remark(text, last.end);
            out.insert_str(at, &format!("{ending}{whole}"));
        }
        None if body > 0 => {
            let below = text[body + 1..].split_inclusive('\n').nth(1);
            let has_gap = below.is_some_and(|it| it.trim().is_empty());
            let gap = if has_gap { "" } else { ending };
            out.insert_str(body + 1, &format!("{ending}{whole}{gap}"));
        }
        None => {
            let at = preamble_end(text);
            let line = line_start(text, at);
            let is_first = text[line..at].trim().is_empty();
            let at = if is_first { line } else { at };
            // And between the head of the file and them.
            let above = without_mark(&text[..at]);
            let is_apart = above
                .lines()
                .next_back()
                .is_none_or(|it| it.trim().is_empty());
            let gap = if is_apart { "" } else { ending };
            let before = if is_first {
                gap.to_string()
            } else {
                ending.repeat(2)
            };
            // A blank line stands between the only imports and the first item.
            let is_near = !text[at..].trim().is_empty() && !text[at..].starts_with(['\r', '\n']);
            let gap = if is_near { ending } else { "" };
            out.insert_str(at, &format!("{before}{whole}{ending}{gap}"));
        }
    }
    out
}
