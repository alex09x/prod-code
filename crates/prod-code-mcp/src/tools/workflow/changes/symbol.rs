/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Edits that name a declaration: its text, its body, what stands beside it, its members and
//! its documentation. Each becomes spans of the file the language server reported on.

use super::code::{Code, reindent};
use super::decl::{Body, Decl, docstring};
use super::doc;
use super::outline::{Outline, Symbol};
use super::placing::{after, deletion, span, without_braces};
use super::spans::Span;
use crate::parameter_object::Language;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum SymbolOp {
    Replace,
    ReplaceBody,
    Delete,
    InsertBefore,
    InsertAfter,
    AddMember,
    AddField,
    AddMethod,
    SetDoc,
}

/// An edit of the declaration `symbol`, looked up in `path` when it is given.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SymbolEdit {
    pub op: SymbolOp,
    pub symbol: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default, alias = "new")]
    pub text: String,
}

impl SymbolEdit {
    pub fn spans(&self, code: &Code, outline: &Outline) -> Result<Vec<Span>> {
        let symbol = outline.target();
        let decl = Decl::locate(code, symbol.range.clone(), symbol.name_at);
        let name = &self.symbol;
        ensure!(
            self.op == SymbolOp::Delete || !self.text.trim().is_empty(),
            "`text` is missing for {name}"
        );
        let own_lines = || {
            ensure!(
                decl.own_lines,
                "{name} shares its line with other code; edit the text instead"
            );
            Ok(())
        };
        let indent = code.indent(decl.head);
        let blank = |text: &str| {
            let many = code.text[decl.head..decl.end].contains('\n') || text.contains('\n');
            if many { "\n" } else { "" }
        };
        match self.op {
            SymbolOp::Replace => {
                let text = reindent(&self.text, indent);
                Ok(vec![span(decl.head, decl.end, text.trim_start())])
            }
            SymbolOp::Delete => {
                own_lines()?;
                Ok(vec![deletion(code, &decl)])
            }
            SymbolOp::InsertBefore => {
                own_lines()?;
                let text = reindent(&self.text, indent);
                let at = decl.outer;
                Ok(vec![span(at, at, &format!("{text}\n{}", blank(&text)))])
            }
            SymbolOp::InsertAfter => {
                own_lines()?;
                Ok(vec![after(code, decl.end, &self.text, indent, true)])
            }
            SymbolOp::ReplaceBody => Ok(vec![self.body(code, &decl)?]),
            SymbolOp::AddMember => self.member(code, &decl),
            SymbolOp::AddField => self.field(code, &decl, outline),
            SymbolOp::AddMethod => self.method(code, &decl, outline),
            SymbolOp::SetDoc => {
                own_lines()?;
                doc::set(code, &decl, &self.text)
                    .with_context(|| format!("documentation of {name}"))
            }
        }
    }

    /// The signature, the comments above it and a documentation string stay as they are.
    fn body(&self, code: &Code, decl: &Decl) -> Result<Span> {
        let name = &self.symbol;
        let indent = code.indent(decl.head).to_string();
        match decl.body(code) {
            Some(Body::Braces { open, close }) => {
                let header = code.text[decl.head..open].trim_end();
                ensure!(
                    header.contains('(') || header.ends_with("=>"),
                    "{name} is no function; use replace, add_field or add_member"
                );
                let text = without_braces(code.language, &self.text);
                let inner = reindent(text, &code.deeper(&indent));
                Ok(span(open + 1, close, &format!("\n{inner}\n{indent}")))
            }
            Some(Body::Suite {
                colon,
                start,
                end,
                inline,
            }) => {
                let inner = reindent(&self.text, &code.deeper(&indent));
                if inline {
                    return Ok(span(colon + 1, end, &format!("\n{inner}")));
                }
                let kept = docstring(code, start, end)
                    .filter(|_| docstring_of(&self.text).is_none())
                    .map(|doc| doc.end);
                Ok(match kept {
                    Some(at) => span(at, end, &format!("\n{inner}")),
                    None => span(start, end, &inner),
                })
            }
            None => bail!("{name} has no body to replace"),
        }
    }

    /// `text` as the last member of the container.
    fn member(&self, code: &Code, decl: &Decl) -> Result<Vec<Span>> {
        let indent = code.indent(decl.head).to_string();
        let inner = code.deeper(&indent);
        match decl.body(code) {
            Some(Body::Braces { open, close }) => {
                let content = code.text[open + 1..close].trim_end();
                let text = reindent(&self.text, &inner);
                let gap = if content.trim().is_empty() || !text.contains('\n') {
                    ""
                } else {
                    "\n"
                };
                Ok(vec![span(
                    open + 1 + content.len(),
                    close,
                    &format!("\n{gap}{text}\n{indent}"),
                )])
            }
            Some(Body::Suite { start, end, .. }) => {
                let suite = code.text[start..end].trim();
                if matches!(suite, "pass" | "...") {
                    let text = reindent(&self.text, &inner);
                    return Ok(vec![span(
                        start,
                        end,
                        &format!("{}{text}", eol_if_inline(code, start)),
                    )]);
                }
                Ok(vec![after(code, end, &self.text, &inner, true)])
            }
            None => bail!("{} has no body to add to", self.symbol),
        }
    }

    /// `text` after the last field, or as the first member of a container without one.
    fn field(&self, code: &Code, decl: &Decl, outline: &Outline) -> Result<Vec<Span>> {
        let name = &self.symbol;
        let owner = outline.target();
        let commas = match (code.language, owner.kind) {
            (Language::Java, Symbol::ENUM) => {
                bail!("fields of a Java enum are not supported; use insert_after with a member")
            }
            (Language::Rust, _) => true,
            (Language::Swift, _) => false,
            (_, Symbol::ENUM) => true,
            _ => false,
        };
        let body = decl.body(code);
        if commas {
            let Some(Body::Braces { open, close }) = body else {
                bail!("{name} has no fields in braces");
            };
            let mut spans = Vec::new();
            if let Some(last) = code.last_code(open + 1, close)
                && code.code(last) != Some(b',')
            {
                spans.push(span(last + 1, last + 1, ","));
            }
            let text = format!("{},", self.text.trim().trim_end_matches(','));
            let with_comma = Self {
                text,
                ..self.clone()
            };
            let member = with_comma.member(code, decl)?.remove(0);
            match spans.pop() {
                // Both at one place: the comma first.
                Some(comma) if comma.start == member.start => Ok(vec![Span {
                    text: format!(",{}", member.text),
                    ..member
                }]),
                Some(comma) => Ok(vec![comma, member]),
                None => Ok(vec![member]),
            }
        } else {
            let last = outline
                .children(outline.target)
                .filter(|child| child.is_field())
                .map(|child| Decl::locate(code, child.range.clone(), child.name_at))
                .rfind(|child| child.own_lines && direct(code, decl, body, child));
            if let Some(last) = last {
                let indent = code.indent(last.head);
                return Ok(vec![after(code, last.end, &self.text, indent, false)]);
            }
            let inner = code.deeper(code.indent(decl.head));
            match body {
                Some(Body::Braces { open, close }) => {
                    if code.text[open + 1..close].trim().is_empty() {
                        return self.member(code, decl);
                    }
                    let text = reindent(&self.text, &inner);
                    Ok(vec![span(open + 1, open + 1, &format!("\n{text}"))])
                }
                Some(Body::Suite {
                    start,
                    end,
                    inline: false,
                    ..
                }) if !matches!(code.text[start..end].trim(), "pass" | "...") => {
                    match docstring(code, start, end) {
                        Some(doc) => Ok(vec![after(code, doc.end, &self.text, &inner, false)]),
                        None => {
                            let text = reindent(&self.text, &inner);
                            Ok(vec![span(start, start, &format!("{text}\n"))])
                        }
                    }
                }
                _ => self.member(code, decl),
            }
        }
    }

    /// `text` as a method: in the class, in the type's own `impl` of a Rust file, and after the
    /// type and the methods it has in Go.
    fn method(&self, code: &Code, decl: &Decl, outline: &Outline) -> Result<Vec<Span>> {
        let name = &outline.target().name;
        match code.language {
            Language::C => bail!("C has no methods"),
            Language::Go => {
                let last = outline
                    .symbols
                    .iter()
                    .filter(|symbol| is_go_method_of(code, symbol, name))
                    .map(|symbol| Decl::locate(code, symbol.range.clone(), symbol.name_at).end)
                    .max();
                Ok(vec![after(
                    code,
                    last.unwrap_or(decl.end).max(decl.end),
                    &self.text,
                    "",
                    true,
                )])
            }
            Language::Rust if !outline.target().is_impl() => {
                let own = outline.symbols.iter().find(|symbol| {
                    symbol.is_impl() && impl_target(&symbol.name).as_deref() == Some(name)
                });
                if let Some(own) = own {
                    let decl = Decl::locate(code, own.range.clone(), own.name_at);
                    return self.member(code, &decl);
                }
                let generic = code.text[outline.target().name_at..]
                    .strip_prefix(name.as_str())
                    .is_some_and(|rest| rest.trim_start().starts_with('<'));
                ensure!(
                    !generic,
                    "{name} is generic and has no `impl` in this file; insert the whole `impl` after it"
                );
                let indent = code.indent(decl.head);
                let inner = reindent(&self.text, &code.deeper(""));
                let block = format!("impl {name} {{\n{inner}\n}}");
                Ok(vec![after(code, decl.end, &block, indent, true)])
            }
            _ => self.member(code, decl),
        }
    }
}

fn eol_if_inline(code: &Code, start: usize) -> &'static str {
    if code.line_start(start) == start {
        ""
    } else {
        "\n"
    }
}

fn docstring_of(text: &str) -> Option<()> {
    let start = text.trim_start().trim_start_matches(['r', 'R']);
    (start.starts_with("\"\"\"") || start.starts_with("'''")).then_some(())
}

/// Whether a field a server lists under the container is written right in its body: pyright also
/// lists what a method assigns to `self`.
fn direct(code: &Code, owner: &Decl, body: Option<Body>, child: &Decl) -> bool {
    match body {
        Some(Body::Braces { open, close }) => {
            let mut at = open + 1;
            while at < child.head {
                at = match code.code(at) {
                    Some(b'(' | b'[' | b'{') => code.close_of(at).map_or(close, |end| end + 1),
                    _ => at + 1,
                };
            }
            at == child.head
        }
        Some(Body::Suite { start, .. }) => {
            child.head >= start
                && code.indent(child.head).len() > code.indent(owner.head).len()
                && code
                    .first_code(start, child.end)
                    .is_none_or(|first| code.indent(first) == code.indent(child.head))
        }
        None => false,
    }
}

/// `Foo` of `impl Foo` and `impl<T> Foo<T>`, and nothing for a trait's `impl`.
fn impl_target(name: &str) -> Option<String> {
    let mut rest = name.strip_prefix("impl")?.trim_start();
    if rest.starts_with('<') {
        let mut depth = 0;
        let end = rest.char_indices().find(|(_, c)| {
            depth += i32::from(*c == '<') - i32::from(*c == '>');
            depth == 0
        })?;
        rest = rest[end.0 + 1..].trim_start();
    }
    if rest.contains(" for ") {
        return None;
    }
    Some(rest.split(['<', ' ']).next()?.to_string())
}

fn is_go_method_of(code: &Code, symbol: &Symbol, owner: &str) -> bool {
    let line = code.line(code.line_start(symbol.range.start));
    line.strip_prefix("func (")
        .and_then(|rest| rest.split_once(')'))
        .is_some_and(|(receiver, _)| {
            let named = receiver.split_whitespace().last().unwrap_or_default();
            named.trim_start_matches('*').split('[').next() == Some(owner)
        })
}
