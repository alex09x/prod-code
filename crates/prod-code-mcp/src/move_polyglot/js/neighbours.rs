/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What the item uses of the file that it leaves. That file shows it from now on, and the new one
//! imports it.

use std::ops::Range;
use std::path::{Path, PathBuf};

use oxc_ast::ast::{Declaration, Statement};
use oxc_span::GetSpan;

use super::clause::clauses;
use super::item::{place_of_export, used_in};
use super::module::Module;
use super::place::{Kind, Wanted, beside_others, with_import};
use super::read::{Source, declaration, is_type, names_of, range, read};
use super::rewrite::Planner;
use super::words::closed;
use crate::move_polyglot::edits::{Edits, newline};
use crate::parameter_object::Language;

/// How the old file has a name that the item uses.
enum Neighbour {
    /// Others can import it by this name.
    Shown(String),
    /// Nobody else can.
    Hidden,
    /// `declare const VERSION: string;` tells the compiler what is there anyway.
    Ambient(Vec<Range<usize>>),
    /// It can have no `export`.
    Fixed,
}

fn neighbour(source: &Source, name: &str, is_wanted_as_type: bool) -> Neighbour {
    let body = source.program.body.iter();
    let own: Vec<&Statement> = body
        .filter(|it| names_of(it).iter().any(|it| it == name))
        .collect();
    let declared = |it: &&Statement| declaration(it).is_some_and(Declaration::declare);
    let import = |it: &Statement| {
        matches!(
            declaration(it),
            Some(Declaration::TSImportEqualsDeclaration(_))
        )
    };
    for statement in &own {
        match statement {
            Statement::ExportDeclaration(_) => return Neighbour::Shown(name.to_string()),
            Statement::ExportDefaultDeclaration(_) => {
                return Neighbour::Shown("default".to_string());
            }
            _ if import(statement) => return Neighbour::Fixed,
            _ => {}
        }
    }
    let lists = clauses(source.program);
    let lists = lists
        .iter()
        .filter(|it| it.is_export && it.source.is_none());
    let entries = lists.flat_map(|list| list.entries.iter().map(|it| (list.is_type, it)));
    let is_word = |it: &str| it.chars().all(|c| c.is_alphanumeric() || "_$".contains(c));
    let mut others = entries.filter(|(is_type, it)| {
        it.name == name && is_word(&it.other) && (is_wanted_as_type || !(*is_type || it.is_type))
    });
    if let Some((_, first)) = others.next() {
        let same = first.other == name || others.any(|(_, it)| it.other == name);
        let other = if same { name } else { first.other.as_str() };
        return Neighbour::Shown(other.to_string());
    }
    let mut ambient = own.iter().filter(|it| declared(it) && !is_type(it));
    if !own.is_empty() && ambient.clone().count() == own.len() {
        return Neighbour::Ambient(ambient.map(|it| range(it.span())).collect());
    }
    match ambient.next() {
        Some(_) => Neighbour::Fixed,
        None => Neighbour::Hidden,
    }
}

impl Planner<'_> {
    /// `text` of the new file with an import of each of `names`, which the old file has itself.
    pub fn with_old(&mut self, mut text: String, names: Vec<String>, around: &[PathBuf]) -> String {
        let (item, old, new) = (self.route.item, self.route.old, self.route.new);
        let (from, to) = (self.called(old), self.called(new));
        let packages = &self.route.files.packages;
        let is_foreign = packages.around(old) != packages.around(new);
        let module = self.before.module(old);
        let types = module.as_ref().as_ref().map(|it| it.declared.clone());
        let types = types.unwrap_or_default();
        let has_types = Language::of(new) == Some(Language::TypeScript);
        let path = self.path_to_old(&text, around);
        let rest = read(self.text, old, |source| {
            used_in(source, |at| !item.has(at), &item.name)
        });
        let rest = rest.unwrap_or_default();
        for name in names {
            let is_type = has_types
                && (types.get(&name).is_some_and(|only| *only) || item.typed.contains(&name));
            let found = read(self.text, old, |source| neighbour(source, &name, is_type));
            let problem = match &found {
                Ok(Neighbour::Ambient(spans)) => {
                    let is_alone = !rest.contains(&name);
                    let spans = spans.iter().map(|it| (it.clone(), is_alone));
                    self.along.extend(spans);
                    continue;
                }
                Ok(Neighbour::Fixed) | Err(_) => Some(format!("which {to} does not have")),
                _ if is_foreign => {
                    Some(format!("which is in another package. Move `{name}` first"))
                }
                Ok(Neighbour::Shown(_)) => None,
                Ok(Neighbour::Hidden) if self.before.shown(old).names.contains_key(&name) => {
                    Some(format!("which exports another `{name}`"))
                }
                Ok(Neighbour::Hidden) => closed(self.root, old, self.text).map(|why| {
                    format!("which can export nothing for it: {why}. Move `{name}` first")
                }),
            };
            if let Some(problem) = problem {
                self.problems
                    .push(format!("the item uses `{name}` of {from}, {problem}"));
                continue;
            }
            let (kind, entry) = match &found {
                Ok(Neighbour::Shown(other)) if other == "default" => (Kind::Default, name.clone()),
                Ok(Neighbour::Shown(other)) if *other != name => {
                    (Kind::Named, format!("{other} as {name}"))
                }
                _ => (Kind::Named, name.clone()),
            };
            if let Ok(Neighbour::Hidden) = found {
                let alone = match rest.contains(&name) {
                    true => "",
                    false => ", and nothing else there uses it",
                };
                self.notes
                    .push(format!("{from}: exports `{name}` now{alone}"));
                self.shown.push(name.clone());
            }
            let wanted = Wanted {
                kind,
                entry: &entry,
                module: &path,
                is_type,
                attributes: "",
                above: "",
            };
            text = with_import(&text, new, &wanted);
            self.notes
                .push(format!("{to}: imports `{name}` from `{path}`"));
        }
        text
    }

    /// Whether the old file and `text` of the new one both only tell the compiler of `name`.
    pub fn is_ambient(&self, text: &str, name: &str) -> bool {
        let is_it = |text: &str, file: &Path| {
            let found = read(text, file, |source| neighbour(source, name, false));
            matches!(found, Ok(Neighbour::Ambient(_)))
        };
        is_it(self.text, self.route.old) && is_it(text, self.route.new)
    }

    /// How `text` of the new file names the old one, or how paths are written elsewhere.
    fn path_to_old(&self, text: &str, around: &[PathBuf]) -> String {
        let (files, old, new) = (self.route.files, self.route.old, self.route.new);
        let module = read(text, new, Module::of).unwrap_or_default();
        let clauses = module.clauses.iter().filter(|it| it.source.is_some());
        let mut names = clauses.map(|it| &it.module);
        let there = names.find(|it| files.find_itself(new, it).as_deref() == Some(old));
        there.cloned().unwrap_or_else(|| {
            let like = self.way_of_writing(around);
            files.name(new, old, &like, old)
        })
    }
}

/// `text` of `file` with an export of what it declares as `name`: in front of the declaration, or in
/// the list of a file that has one for that.
pub(super) fn with_shown(text: &str, file: &Path, name: &str) -> String {
    let edits = read(text, file, |source| {
        let mut edits = Edits::default();
        let body = &source.program.body;
        let is_own = |it: &&Statement| names_of(it).iter().any(|it| it == name);
        let own: Vec<&Statement> = body.iter().filter(is_own).collect();
        let clauses = clauses(source.program);
        let is_list = |it: &&super::clause::Clause| {
            it.is_export && it.source.is_none() && !it.is_type && !it.entries.is_empty()
        };
        let list = clauses.iter().find(is_list);
        let mut others = body.iter();
        let has_words = others.any(|it| matches!(it, Statement::ExportDeclaration(_)));
        // Two of one name are overloads there, and here two exports.
        let is_twice = own.len() > 1 && !source.program.source_type.is_typescript();
        let has_more = own.iter().any(|it| names_of(it).len() > 1);
        let by_list = has_more || is_twice || (list.is_some() && !has_words);
        if !by_list || own.iter().any(|it| is_type(it)) {
            for statement in own {
                let at = place_of_export(text, statement);
                edits.replace(at..at, "export ");
            }
            return edits;
        }
        if let Some(list) = list {
            for (at, added) in beside_others(text, list, name) {
                edits.replace(at..at, added);
            }
            return edits;
        }
        let newline = newline(text);
        let is_open = !text.is_empty() && !text.ends_with('\n');
        let gap = if is_open { newline } else { "" };
        let end = text.len();
        edits.replace(
            end..end,
            format!("{gap}{newline}export {{ {name} }};{newline}"),
        );
        edits
    });
    edits.map_or_else(|_| text.to_string(), |it| it.apply(text))
}
