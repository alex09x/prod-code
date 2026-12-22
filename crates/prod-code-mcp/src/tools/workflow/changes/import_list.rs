/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Taking one name out of the list of an import statement.

use super::code::Code;
use super::placing::span;
use super::spans::Span;
use crate::parameter_object::Language;
use anyhow::{Result, bail, ensure};
use std::ops::Range;

/// The statement's list without `name`, or `None` when it holds nothing else.
pub(super) fn without_name(
    code: &Code,
    statement: &Range<usize>,
    name: &str,
) -> Result<Option<Span>> {
    let list = match code.language {
        Language::Python => {
            let text = &code.text[statement.clone()];
            let keyword = if text.starts_with("from") {
                " import "
            } else {
                "import "
            };
            let at = statement.start + text.find(keyword).unwrap_or(0) + keyword.len();
            match code.first_code(at, statement.end) {
                Some(open) if code.code(open) == Some(b'(') => {
                    open + 1..code.close_of(open).unwrap_or(statement.end)
                }
                _ => at..statement.end,
            }
        }
        _ => match (statement.clone()).find(|at| code.code(*at) == Some(b'{')) {
            Some(open) => open + 1..code.close_of(open).unwrap_or(statement.end),
            None => bail!("the import has no list to take {name} out of"),
        },
    };
    let mut parts = vec![list.start];
    let mut at = list.start;
    while at < list.end {
        match code.code(at) {
            Some(b'(' | b'[' | b'{') => at = code.close_of(at).unwrap_or(list.end),
            Some(b',') => parts.push(at + 1),
            _ => {}
        }
        at += 1;
    }
    let items: Vec<Range<usize>> = parts
        .iter()
        .enumerate()
        .map(|(index, start)| *start..parts.get(index + 1).copied().unwrap_or(list.end))
        .filter(|item| !code.text[item.clone()].trim().is_empty())
        .collect();
    let named = |item: &Range<usize>| {
        let text = code.text[item.clone()].trim().trim_end_matches(',').trim();
        text == name || text.split_whitespace().next() == Some(name)
    };
    let hits: Vec<_> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| named(item))
        .collect();
    let [(index, item)] = hits[..] else {
        bail!("the import names {name} {} times", hits.len());
    };
    if items.len() == 1 {
        let head = &code.text[statement.start..list.start];
        ensure!(
            !(matches!(code.language, Language::TypeScript | Language::JavaScript)
                && head.contains(',')),
            "{name} is the only name in the list and the statement has a default import; replace the statement"
        );
        return Ok(None);
    }
    // The last name leaves together with the comma before it.
    if index + 1 == items.len() && !code.text[item.clone()].trim_end().ends_with(',') {
        let comma = item.start - 1;
        let end = item.start + code.text[item.clone()].trim_end().len();
        return Ok(Some(span(comma, end, "")));
    }
    let blanks = |text: &str| text.len() - text.trim_start().len();
    // The first name keeps the blank before it for the one that follows.
    let start = item.start
        + if index == 0 {
            blanks(&code.text[item.clone()])
        } else {
            0
        };
    let end = if index == 0 {
        item.end + blanks(&code.text[item.end..list.end])
    } else {
        item.end
    };
    Ok(Some(span(start, end, "")))
}
