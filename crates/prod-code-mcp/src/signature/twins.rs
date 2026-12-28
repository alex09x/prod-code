/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The declarations of one Rust method: that of a trait, and those in the `impl`s of it.

use anyhow::{Context, Result};
use ra_ap_syntax::ast::{self, HasName};
use ra_ap_syntax::{AstNode, Edition, SyntaxNode};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use super::coverage::{self, Aliases, local_type};
use super::modifiers::{check_dropped_parameters, with_async, with_return_type};
use super::parse::{offset_of, param_span, parse_declared};
use super::plan::format_list;
use super::types::{Param, Reference};
use super::util::{display, position_at, read_caller};
use crate::move_item::rust_syntax::unwrapped;

/// A function in a text.
struct Function {
    /// The place of its name, and that of the word `fn`.
    at: usize,
    word: usize,
    has_body: bool,
    /// The name of the trait whose `impl` has it, with its place.
    of: Option<(String, usize)>,
    /// Start of the declaring trait's name.
    trait_at: Option<usize>,
}

/// The functions called `name` in a text.
fn functions(text: &str, name: &str) -> Vec<Function> {
    let tree = unwrapped(text, Edition::Edition2021).tree;
    let start = |it: &SyntaxNode| usize::from(it.text_range().start());
    let all = tree.syntax().descendants().filter_map(ast::Fn::cast);
    let named = all.filter_map(|it| {
        let own = it.name().filter(|it| it.text() == name)?;
        let around = it.syntax().ancestors().nth(2);
        let of = around.clone().and_then(ast::Impl::cast);
        let of = of.and_then(|it| match it.trait_()? {
            ast::Type::PathType(it) => it.path()?.segment()?.name_ref(),
            _ => None,
        });
        let owner = around.and_then(ast::Trait::cast).and_then(|it| it.name());
        Some(Function {
            at: start(own.syntax()),
            word: it.fn_token()?.text_range().start().into(),
            has_body: it.body().is_some(),
            of: of.map(|it| (it.text().to_string(), start(it.syntax()))),
            trait_at: owner.map(|it| start(it.syntax())),
        })
    });
    named.collect()
}

/// The declarations of a method, each by its number among the functions of its name in a file. A
/// rewrite of the calls moves them, and leaves them in their order.
pub(super) struct Twins {
    aliases: Aliases,
    name: String,
    /// The one that the change is asked for.
    own: usize,
    others: BTreeMap<PathBuf, Vec<usize>>,
}

/// What a change does to the parameters.
pub(super) struct List<'l> {
    /// The place of each new parameter in the old list, or its text.
    pub args: &'l [Option<usize>],
    pub adds: Vec<String>,
    /// How many there were.
    pub count: usize,
}

impl Twins {
    /// Those of the function at `offset` in the `text` of `file`, taken out of `refs`. The others in
    /// there are its calls.
    pub async fn of(
        (remote, root): (SocketAddr, &Path),
        (file, text): (&Path, &str),
        name: &str,
        offset: usize,
        refs: &mut Vec<Reference>,
    ) -> Result<Self> {
        let all = functions(text, name);
        let selected = all.iter().find(|it| it.at == offset);
        let aliases = if selected.is_some_and(|it| it.trait_at.is_some()) {
            coverage::check(root, file, name, offset, refs)?
                .resolve(remote, root, name, refs)
                .await?
        } else {
            Aliases::new()
        };
        let mut known: BTreeMap<PathBuf, Vec<usize>> = BTreeMap::new();
        let mut others: BTreeMap<PathBuf, Vec<usize>> = BTreeMap::new();
        let mut places = |path: &Path, line: u32, col: u32| -> Result<Option<usize>> {
            if path.extension().is_none_or(|it| it != "rs") {
                return Ok(None);
            }
            let text = read_caller(path)?;
            let all = known.entry(path.to_path_buf()).or_insert_with(|| {
                let all = functions(&text, name).into_iter();
                all.map(|it| it.at).collect()
            });
            let at = offset_of(&text, line, col);
            Ok(at.and_then(|at| all.iter().position(|it| *it == at)))
        };
        let mut calls = Vec::new();
        for one in refs.drain(..) {
            match places(&one.0, one.1, one.2)? {
                Some(number) => others.entry(one.0).or_default().push(number),
                None => calls.push(one),
            }
        }
        for numbers in others.values_mut() {
            numbers.sort_unstable();
            numbers.dedup();
        }
        *refs = calls;
        let own = all.iter().position(|it| it.at == offset).with_context(|| {
            format!("cannot identify the declaration of `{name}` in the syntax tree at byte {offset}; check macro expansions; nothing was written")
        })?;
        if let Some(same) = others.get_mut(file) {
            same.retain(|it| *it != own);
        }
        others.retain(|_, it| !it.is_empty());
        Ok(Self {
            aliases,
            name: name.to_string(),
            own,
            others,
        })
    }

    /// Where the parameters of the one that the change is asked for are in `text`.
    pub fn own_list(&self, text: &str) -> Option<(usize, usize)> {
        let all = functions(text, &self.name);
        let own = all.get(self.own)?;
        param_span(text, own.at).map(|(_, open, close)| (open, close))
    }

    /// Refuses to drop a parameter that the body of one of the others uses.
    pub async fn check_dropped(
        &self,
        (remote, root): (SocketAddr, &Path),
        list: &List<'_>,
        force: bool,
    ) -> Result<()> {
        for (path, numbers) in &self.others {
            let text = read_caller(path)?;
            let all = functions(&text, &self.name);
            for one in numbers.iter().filter_map(|it| all.get(*it)) {
                let span = param_span(&text, one.at).filter(|_| one.has_body);
                let Some((_, open, close)) = span else {
                    continue;
                };
                let (_, declared) = parse_declared(&text[open..close]);
                let gone = declared.iter().enumerate();
                let gone = gone.filter(|(index, _)| !list.args.contains(&Some(*index)));
                let gone: Vec<String> = gone.map(|(_, it)| it.name.clone()).collect();
                anyhow::ensure!(
                    declared.len() == list.count,
                    "inconsistent parameter count for `{}` in {}; nothing was written",
                    self.name,
                    path.display()
                );
                let place = check_dropped_parameters(
                    remote, root, path, &declared, &gone, open, close, &text, force,
                );
                place.await.with_context(|| {
                    let line = position_at(&text, one.at).map_or(0, |(line, _)| line);
                    format!("`{}` in {}:{line}", self.name, display(root, path))
                })?;
            }
        }
        Ok(())
    }

    /// Changes the others as the one that was asked for, in the `texts` that have changed already.
    pub fn change(
        &self,
        texts: &mut BTreeMap<PathBuf, String>,
        list: &List,
        (returns, asyncness): (Option<&str>, Option<bool>),
    ) -> Result<()> {
        for (path, numbers) in &self.others {
            let mut text = match texts.get(path) {
                Some(text) => text.clone(),
                None => read_caller(path)?,
            };
            let all = functions(&text, &self.name);
            let mut own: Vec<&Function> = numbers.iter().filter_map(|it| all.get(*it)).collect();
            anyhow::ensure!(
                own.len() == numbers.len(),
                "an implementation of `{}` disappeared during rewriting; nothing was written",
                self.name
            );
            own.sort_by_key(|it| std::cmp::Reverse(it.at));
            for one in own {
                let (_, open, close) = param_span(&text, one.at).with_context(|| {
                    format!("cannot read `{}` in {}", self.name, path.display())
                })?;
                let (receiver, declared) = super::syntax::declared(&text[open..close])
                    .context("cannot read implementation parameters; nothing was written")?;
                anyhow::ensure!(
                    declared.len() == list.count,
                    "inconsistent parameter count for `{}` in {}; nothing was written",
                    self.name,
                    path.display()
                );
                let alias = self.aliases.get(path);
                let mut adds = list.adds.iter().map(|arg| local_type(arg, alias));
                let new = list.args.iter().filter_map(|it| match it {
                    Some(index) => Some(declared[*index].raw.clone()),
                    None => adds.next(),
                });
                let new: Vec<String> = new.collect();
                let new = format_list(&text[open..close], receiver.as_deref(), &new);
                text.replace_range(open..close, &new);
                if let Some(returns) = returns {
                    text = with_return_type(&text, open + new.len(), &local_type(returns, alias)).1;
                }
                if let Some(want) = asyncness {
                    text = with_async(&text, one.word, want);
                }
            }
            texts.insert(path.clone(), text);
        }
        Ok(())
    }
}

/// The request without the receiver of a Rust method, which can only stay as it is declared.
pub(super) fn without_receiver(
    (file, line, col): (&Path, u32, u32),
    request: &[Param],
) -> Result<Vec<Param>> {
    let receiver = |it: &Param| match it {
        Param::Keep(it) if matches!(it.as_str(), "self" | "mut self" | "&mut self") => {
            Some(it.clone())
        }
        Param::Borrow(it) if it == "self" => Some("&self".to_string()),
        _ => None,
    };
    let is_rust = file.extension().is_some_and(|it| it == "rs");
    let Some(wanted) = request.iter().find_map(receiver).filter(|_| is_rust) else {
        return Ok(request.to_vec());
    };
    let text = read_caller(file)?;
    let span = offset_of(&text, line, col).and_then(|at| param_span(&text, at));
    let (name, open, close) = span.context("no function is declared at the place")?;
    let declared = parse_declared(&text[open..close]).0.unwrap_or_default();
    anyhow::ensure!(
        declared == wanted,
        "`{name}` {}, and this tool does not change that; nothing was written. `code_make_static` \
         and `code_convert_to_method` turn a method into a function and back",
        match declared.as_str() {
            "" => "takes no `self`".to_string(),
            declared => format!("takes `{declared}`"),
        }
    );
    let others = request.iter().filter(|it| receiver(it).is_none());
    Ok(others.cloned().collect())
}

/// The method of a trait that the function at the place implements, and the request in the names of
/// the parameters there. A change of one `impl` alone never compiles.
pub(super) async fn of_trait(
    (remote, root): (SocketAddr, &Path),
    (file, line, col): (&Path, u32, u32),
    request: &[Param],
) -> Result<Option<(Reference, Vec<Param>)>> {
    let text = read_caller(file)?;
    let Some(offset) = offset_of(&text, line, col) else {
        return Ok(None);
    };
    let Some((name, open, close)) = param_span(&text, offset) else {
        return Ok(None);
    };
    let own = functions(&text, &name)
        .into_iter()
        .find(|it| it.at == offset);
    let Some((called, at)) = own.and_then(|it| it.of) else {
        return Ok(None);
    };
    let at = position_at(&text, at)?;
    let params = serde_json::json!({
        "textDocument": { "uri": url::Url::from_file_path(file).ok().map(|it| it.to_string()) },
        "position": { "line": at.0 - 1, "character": at.1 - 1 },
    });
    let method = "textDocument/definition";
    let found = crate::tools::execute_lsp_query(remote, root, file, method, params).await?;
    let found = match found {
        one @ serde_json::Value::Object(_) => serde_json::json!([one]),
        many => many,
    };
    let found = super::references::parse_locations(&found)?;
    let there = found.into_iter().find(|(path, ..)| path.starts_with(root));
    let (path, line, col) = there.with_context(|| {
        format!(
            "`{name}` is a method of the trait `{called}`, which is not in this checkout and says \
             what it takes; nothing was written"
        )
    })?;
    let trait_text = read_caller(&path)?;
    let at = offset_of(&trait_text, line, col).context("invalid trait location")?;
    let mut own = functions(&trait_text, &name).into_iter();
    let own = own.find(|it| it.trait_at == Some(at));
    let own = own.with_context(|| {
        let place = display(root, &path);
        format!("the trait `{called}` has no method `{name}` in {place}; nothing was written")
    })?;
    let at = own.at;
    let (_, declared) = parse_declared(&text[open..close]);
    let span = param_span(&trait_text, at).map(|(_, open, close)| open..close);
    let (_, of_trait) = parse_declared(&trait_text[span.unwrap_or(0..0)]);
    let renamed = |name: &String| -> String {
        let index = declared.iter().position(|it| it.name == *name);
        let other = index.and_then(|it| of_trait.get(it));
        other.map_or(name.clone(), |it| it.name.clone())
    };
    let request = request.iter().map(|it| match it {
        Param::Keep(name) => Param::Keep(renamed(name)),
        Param::Borrow(name) => Param::Borrow(renamed(name)),
        other => other.clone(),
    });
    let (line, col) = position_at(&trait_text, at)?;
    Ok(Some(((path, line, col), request.collect())))
}
