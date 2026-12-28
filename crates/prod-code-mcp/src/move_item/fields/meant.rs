/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What the item has of values, `shelf.size` and `shelf.check()`. The analyzer tells it for the code
//! that is compiled here, also where another field or function of the name is behind a private one.

use super::members::declared;
use super::plain;
use crate::move_item::execute::Job;
use crate::move_item::item::{offset_of, resolve_type_def};
use crate::move_item::needs::tokens;
use crate::move_item::ownership::Owner;
use crate::move_item::rust_syntax::{item_at, range, unwrapped, visibility};
use crate::move_item::world::{Place, World, is_condition, module_at};
use crate::signature::position_at;
use ra_ap_syntax::ast::{self, HasName};
use ra_ap_syntax::{AstNode, SyntaxNode, SyntaxToken, T};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// The most places that the analyzer is asked about.
const MOST_ASKED: usize = 100;

/// A name behind a dot.
struct Access {
    name: String,
    at: usize,
    is_call: bool,
    /// It stands in code for some builds.
    is_conditional: bool,
}

/// What such names of the item lead to.
#[derive(Debug, Default)]
pub(in crate::move_item) struct Meant {
    /// The private functions, by the file, the type and the name.
    pub functions: BTreeSet<(PathBuf, String, String)>,
    /// The private fields, by the path of their type.
    pub fields: BTreeMap<Vec<String>, BTreeSet<String>>,
    /// Those in code for other builds, which nobody here knows.
    pub unknown_functions: BTreeSet<String>,
    pub unknown_fields: BTreeSet<String>,
}

/// The names behind the dots in the item at `node`, each value with it once.
fn accesses(node: &SyntaxNode, conditions_at: impl Fn(usize) -> Vec<String>) -> Vec<Access> {
    let words = tokens(node);
    let is_other = |it: &String| is_condition(it) && it != "#[cfg(test)]";
    let mut seen = BTreeSet::new();
    let mut found = Vec::new();
    for at in 1..words.len() {
        let (dot, word) = (&words[at - 1], &words[at]);
        let is_name = word
            .text()
            .starts_with(|it: char| it.is_alphanumeric() || it == '_');
        let is_range = at > 1 && words[at - 2].kind() == T![.] || word.kind() == T![.];
        if dot.kind() != T![.] || !is_name || is_range || word.text() == "await" {
            continue;
        }
        let start = usize::from(word.text_range().start());
        // `shelf.0.size` has `0.size` or `0.1` as one number.
        let name = plain(word.text().split('.').next().unwrap_or_default());
        let next = words.get(at + 1).map(SyntaxToken::kind);
        let is_call = matches!(next, Some(T!['('] | T![::]));
        let attributes = word.parent_ancestors().flat_map(|it| {
            let own = it.children().filter_map(ast::Attr::cast);
            own.map(|it| it.syntax().text().to_string())
                .collect::<Vec<_>>()
        });
        let mut all = attributes.chain(conditions_at(start));
        let is_conditional = all.any(|it| is_other(&it));
        // `job.name` means the same in all of the item, as long as `job` does.
        let is_part = |it: &SyntaxToken| {
            let is_letter = |it: char| it.is_alphanumeric() || it == '_';
            it.kind() == T![.] || it.text().starts_with(is_letter)
        };
        let count = words[..at]
            .iter()
            .rev()
            .take_while(|it| is_part(it))
            .count();
        let above = words[..at - count].last().map_or("", SyntaxToken::text);
        let value = match above {
            // The value of a call can be of another type each time.
            ")" | "]" | "?" | "}" | ">" => start.to_string(),
            _ => words[at - count..at]
                .iter()
                .map(|it| it.text().to_string())
                .collect(),
        };
        if seen.insert((value, name.clone(), is_call, is_conditional)) {
            found.push(Access {
                name,
                at: start,
                is_call,
                is_conditional,
            });
        }
    }
    found
}

/// Whether the text can declare a field or a function of the name that not all of the crate has.
fn declares(text: &str, name: &str, is_call: bool) -> bool {
    let is_letter = |it: char| it.is_alphanumeric() || it == '_';
    if name.starts_with(char::is_numeric) {
        return !is_call && text.contains("struct ");
    }
    let sign = match is_call {
        true => format!("fn {name}"),
        false => format!("{name}:"),
    };
    text.match_indices(&sign).any(|(at, _)| {
        // `pub struct Shelf { size: u8, pub name: String }` can stand on one line.
        let ends = ['\n', '{', '}', ';', '(', ','];
        let own = text[..at].rsplit(ends).next().unwrap_or_default();
        let behind = &text[at + sign.len()..];
        let is_open = own.trim_start().starts_with("pub ") || own.contains("pub(crate)");
        let is_whole = !own.ends_with(is_letter);
        !is_open && is_whole && !behind.starts_with(is_letter) && !behind.starts_with(':')
    })
}

/// The struct or union whose field is at a place, with the field.
fn field_at(tree: &SyntaxNode, at: usize) -> Option<(String, String, SyntaxNode)> {
    let token = tree.token_at_offset((at as u32).into()).right_biased()?;
    let mut around = token.parent_ancestors();
    let (name, field) = around.find_map(|it| {
        if let Some(it) = ast::RecordField::cast(it.clone()) {
            return Some((plain(it.name()?.text()), it.syntax().clone()));
        }
        let it = ast::TupleField::cast(it)?;
        let before = it.syntax().siblings(ra_ap_syntax::Direction::Prev).skip(1);
        let index = before.filter(|it| ast::TupleField::can_cast(it.kind()));
        Some((index.count().to_string(), it.syntax().clone()))
    })?;
    let of = field.ancestors().find_map(ast::Item::cast)?;
    let of = of.syntax().children().find_map(ast::Name::cast)?;
    Some((plain(of.text()), name, field))
}

/// Code that moves, in a file as it is.
pub(super) struct Source {
    file: PathBuf,
    /// The item, or all of the file.
    pub node: SyntaxNode,
    pub old: Place,
}

/// That of the item, or of all files of a module.
pub(super) fn sources(job: &Job, before: &World) -> Vec<Source> {
    let Some(later) = &job.plan.later else {
        let node = item_at(job.source, job.line, Some(&job.name), job.edition);
        let own = node.zip(old_place(job, before)).map(|(node, old)| Source {
            file: job.file.to_path_buf(),
            node,
            old,
        });
        return own.into_iter().collect();
    };
    let files = later.moved.values().filter_map(|file| {
        let mut nodes = before.nodes_of(file).filter(|it| it.scope.start == 0);
        let old = before.top(nodes.next()?)?;
        let tree = unwrapped(&old.file.text, old.file.edition).tree;
        Some(Source {
            file: file.clone(),
            node: tree.syntax().clone(),
            old,
        })
    });
    files.collect()
}

/// Asks what the names behind the dots of the item lead to, as far as something private can be meant.
pub(in crate::move_item) async fn meant(job: &Job<'_>) -> Meant {
    let mut answers = Vec::new();
    for (file, it) in asked(job) {
        let text = job.plan.before().text(&file).unwrap_or_default();
        let place = position_at(&text, it.at).unwrap_or_default();
        let ask = resolve_type_def(job.remote, job.root, &file, place);
        let ask = async { Ok(ask.await) };
        let known = job.budget.run("asking for private fields", ask).await;
        answers.push((it, known.ok().flatten()));
    }
    told(job, answers)
}

/// The module of the item before the move.
fn old_place(job: &Job, before: &World) -> Option<Place> {
    let from = &job.plan.from[0];
    let places = before.places(&from.identity, &from.module.segments);
    places.into_iter().find(|it| it.file.owner.file == job.file)
}

/// The names to ask about, each with its file.
fn asked(job: &Job) -> Vec<(PathBuf, Access)> {
    let before = job.plan.before();
    let sources = sources(job, &before);
    let own = before
        .nodes()
        .filter(|it| it.scope.start == 0 && it.identity == job.plan.from[0].identity);
    // What is private to a module those below it can have, and no others.
    let (old, new) = (
        &job.plan.from[0].module.segments,
        &job.plan.to[0].module.segments,
    );
    let is_left = |it: &&Owner| {
        let modules = before.top(it).map_or(Vec::new(), |it| it.siblings());
        let mut modules = modules.iter().map(|it| it.module());
        modules.any(|it| old.starts_with(it) && !new.starts_with(it))
    };
    let own = own.filter(|it| job.plan.later.is_none() || is_left(it));
    let texts: Vec<_> = own.filter_map(|it| before.text(&it.file)).collect();
    let can_be = |it: &Access| {
        texts
            .iter()
            .any(|text| declares(text, &it.name, it.is_call))
    };
    let all = sources.iter().flat_map(|source| {
        let view = unwrapped(&source.old.file.text, source.old.file.edition);
        let here = before.conditions_of(&source.old);
        let all = accesses(&source.node, |at| {
            let own = before.told(source.old.krate(), view.conditions_at(at));
            [here.as_slice(), &own].concat()
        });
        let all = all.into_iter().filter(can_be);
        all.map(|it| (source.file.clone(), it)).collect::<Vec<_>>()
    });
    all.take(MOST_ASKED).collect()
}

/// A file, and the place in it, from 0 on.
type Declared = (String, u64, u64);

/// What the answers say.
fn told(job: &Job, answers: Vec<(Access, Option<Declared>)>) -> Meant {
    let mut meant = Meant::default();
    let before = job.plan.before();
    let sources = sources(job, &before);
    let krate = &job.plan.from[0].identity;
    let own: Vec<&Owner> = before
        .nodes()
        .filter(|it| it.scope.start == 0 && it.identity == *krate)
        .collect();
    let to = before.places(krate, &job.plan.to[0].module.segments);
    for (it, known) in answers {
        let Some((uri, line, column)) = known else {
            if it.is_conditional {
                match it.is_call {
                    true => meant.unknown_functions.insert(it.name),
                    false => meant.unknown_fields.insert(it.name),
                };
            }
            continue;
        };
        let file = url::Url::parse(&uri)
            .ok()
            .and_then(|it| it.to_file_path().ok());
        let owner = own.iter().find(|one| Some(&one.file) == file.as_ref());
        let Some((owner, text)) = owner.and_then(|it| Some((*it, before.text(&it.file)?))) else {
            continue;
        };
        let Some(at) = offset_of(&text, line as u32 + 1, column as u32 + 1) else {
            continue;
        };
        let mut moving = sources.iter();
        if moving.any(|it| it.file == owner.file && range(&it.node).contains(&at)) {
            continue;
        }
        let tree = unwrapped(&text, owner.edition).tree;
        let modules = before.top(owner).map_or(Vec::new(), |it| it.siblings());
        let Some(home) = module_at(&modules, at) else {
            continue;
        };
        let is_closed = |node: &SyntaxNode| {
            let own = visibility(node);
            let is_open = |to: &Place| before.is_open(own.as_deref(), home, to);
            // A new module is no place yet, and not one below that of the item.
            let is_below = job.plan.to[0].module.segments.starts_with(home.module());
            let is_open = match to.is_empty() {
                true => matches!(own.as_deref(), Some("pub" | "pub(crate)")) || is_below,
                false => to.iter().all(is_open),
            };
            !is_open
        };
        if it.is_call {
            let all = declared(tree.syntax()).into_iter();
            let mut own =
                all.filter(|(_, name, node)| *name == it.name && range(node).contains(&at));
            if let Some((of, name, _)) = own.next().filter(|(.., node)| is_closed(node)) {
                meant.functions.insert((owner.file.clone(), of, name));
            }
        } else if let Some((of, name, _)) =
            field_at(tree.syntax(), at).filter(|it| is_closed(&it.2))
        {
            let path = [home.module(), &[of]].concat();
            meant.fields.entry(path).or_default().insert(name);
        }
    }
    meant
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::move_item::rust_syntax::parse;
    use ra_ap_syntax::Edition;

    #[test]
    fn the_names_behind_dots_are_found_once() {
        let text = "fn all(&self, shelf: &Shelf) {\n    self.items.len(); self.items.len(); shelf.0.size; 0..3;\n    \
                    #[cfg(feature = \"fast\")]\n    shelf.sort::<u8>();\n    f!(shelf.told, ..shelf);\n    a.await\n}\n";
        let tree = parse(text, Edition::CURRENT);
        let found = accesses(tree.syntax(), |_| Vec::new());
        let told = found.iter().map(|it| {
            assert!(text[it.at..].starts_with(&it.name));
            let call = if it.is_call { "()" } else { "" };
            let when = if it.is_conditional { "?" } else { "" };
            format!("{}{call}{when}", it.name)
        });
        let told: Vec<String> = told.collect();
        assert_eq!(told.join(" "), "items len() 0 size sort()? told");
    }

    #[test]
    fn a_text_tells_whether_it_can_have_a_private_one() {
        let text = "pub struct Shelf {\n    size: u8,\n    pub name: String,\n    pub(super) at: u8,\n}\npub struct Row { one: u8, pub two: u8 }\n\
                    impl Shelf {\n    fn check(&self) {}\n    pub fn told(&self) {}\n}\n";
        let told = |name: &str, is_call: bool| declares(text, name, is_call);
        assert!(told("size", false) && told("at", false) && told("check", true));
        assert!(!told("name", false) && !told("told", true) && !told("che", true));
        assert!(!told("ize", false) && !told("size", true));
        assert!(told("one", false) && !told("two", false));
        let tree = parse("struct Pair(u8, Vec<u8>);", Edition::CURRENT);
        let at = |it: usize| field_at(tree.syntax(), it).map(|it| (it.0, it.1));
        let pair = |index: &str| Some(("Pair".to_string(), index.to_string()));
        assert_eq!((at(12), at(16), at(3)), (pair("0"), pair("1"), None));
    }
}
