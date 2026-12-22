/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Documentation of a declaration, in the form its language has for it.

use super::code::{Code, reindent};
use super::decl::{Body, Decl, docstring};
use super::placing::span;
use super::spans::Span;
use crate::parameter_object::Language;
use anyhow::{Result, bail, ensure};

/// Puts `text` where the documentation is, or adds it where there is none. Ordinary comments
/// and attributes stay.
pub(super) fn set(code: &Code, decl: &Decl, text: &str) -> Result<Vec<Span>> {
    if code.language == Language::Python {
        return python(code, decl, text);
    }
    let indent = code.indent(decl.head);
    let written = written(code.language, text)?;
    let new = reindent(&written, indent);
    let mut lines = Vec::new();
    let mut at = decl.outer;
    let head_line = code.line_start(decl.head);
    let mut in_block = false;
    while at < head_line {
        let line = code.line(at).trim();
        let is_doc = in_block || begins_doc(code.language, line);
        in_block = (in_block || (is_doc && line.starts_with("/*"))) && !line.ends_with("*/");
        if is_doc {
            lines.push(at);
        }
        at = code.next_line(at);
    }
    // The bare `//` that sets a Go directive apart is not the documentation's.
    while lines.last().is_some_and(|at| code.line(*at).trim() == "//") {
        lines.pop();
    }
    let Some((first, last)) = lines.first().zip(lines.last()) else {
        return Ok(vec![span(decl.outer, decl.outer, &format!("{new}\n"))]);
    };
    let end = code.next_line(*last);
    let mut at = *first;
    for line in &lines {
        ensure!(
            *line == at,
            "it is split by other lines; edit the text instead"
        );
        at = code.next_line(at);
    }
    Ok(vec![span(*first, end, &format!("{new}\n"))])
}

fn begins_doc(language: Language, line: &str) -> bool {
    match language {
        Language::Go => {
            line.starts_with("// ") || line == "//" || (line.starts_with("/*") && line != "/*")
        }
        Language::TypeScript | Language::JavaScript | Language::Java => line.starts_with("/**"),
        _ => {
            (line.starts_with("///") && !line.starts_with("////"))
                || (line.starts_with("/**") && line != "/**/")
        }
    }
}

/// `text` as a comment. One that is written as a comment already is taken as it is.
fn written(language: Language, text: &str) -> Result<String> {
    let text = reindent(text, "");
    if text.starts_with("//") || text.starts_with("/*") {
        let mask = crate::caller_migration::mask::lexical_code_mask(&text, language);
        ensure!(
            !text
                .bytes()
                .zip(&mask)
                .any(|(byte, code)| *code && !byte.is_ascii_whitespace()),
            "`text` holds code besides the comment"
        );
        return Ok(text);
    }
    let mark = match language {
        Language::Go => "//",
        Language::TypeScript | Language::JavaScript | Language::Java => {
            ensure!(!text.contains("*/"), "`text` contains `*/`");
            if !text.contains('\n') {
                return Ok(format!("/** {text} */"));
            }
            let lines: Vec<_> = text
                .lines()
                .map(|line| format!(" * {line}").trim_end().to_string())
                .collect();
            return Ok(format!("/**\n{}\n */", lines.join("\n")));
        }
        _ => "///",
    };
    Ok(text
        .lines()
        .map(|line| format!("{mark} {line}").trim_end().to_string())
        .collect::<Vec<_>>()
        .join("\n"))
}

fn python(code: &Code, decl: &Decl, text: &str) -> Result<Vec<Span>> {
    let Some(Body::Suite {
        start,
        end,
        inline: false,
        ..
    }) = decl.body(code)
    else {
        bail!("only a function or class with a body on lines of its own takes a docstring");
    };
    let indent = code.deeper(code.indent(decl.head));
    let plain = reindent(text, "");
    let quoted = if plain.starts_with("\"\"\"") || plain.starts_with("r\"\"\"") {
        plain
    } else {
        ensure!(!plain.contains("\"\"\""), "`text` contains `\"\"\"`");
        ensure!(
            !plain.contains('\\'),
            "`text` contains a backslash; give it as r\"\"\"...\"\"\""
        );
        if plain.contains('\n') || plain.ends_with('"') {
            format!("\"\"\"{plain}\n\"\"\"")
        } else {
            format!("\"\"\"{plain}\"\"\"")
        }
    };
    let new = reindent(&quoted, &indent);
    Ok(vec![match docstring(code, start, end) {
        Some(old) => span(old.start, old.end, new.trim_start()),
        None => span(start, start, &format!("{new}\n")),
    }])
}
