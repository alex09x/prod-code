/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The files that have an item from its old file, and the new one, which can be such a file too.

use std::ops::Range;
use std::path::Path;

use anyhow::{Result, bail};

use super::clause::{Clause, Entry, clauses, local_name};
use super::files::Files;
use super::item::Item;
use super::place::{
    Kind, Wanted, attributes, beside_others, lines_of_import, take_out, with_import,
};
use super::read::{Problem, Source, read};
use super::view::View;
use super::whole::uses;
use crate::move_polyglot::edits::{Edits, indent, line_end, newline, tidy};
use crate::move_polyglot::entries::{remark, with_remark};

pub(super) struct Route<'r> {
    pub item: &'r Item,
    pub old: &'r Path,
    pub new: &'r Path,
    pub files: &'r Files,
}

impl Route<'_> {
    fn is_from(&self, file: &Path, clause: &Clause, from: &Path) -> bool {
        let module = clause.source.as_ref().map(|_| &clause.module);
        // The name of a package stays: `old_file` shows the item to those who go by it.
        let found = module.and_then(|it| self.files.find_itself(file, it));
        found.as_deref() == Some(from)
    }

    /// Whether what `file` has by the name `entry` from the module of `clause` is the item, by
    /// whatever way it comes.
    fn is_item(&self, before: &View, file: &Path, clause: &Clause, entry: &str) -> bool {
        let Some(name) = self.item.exported() else {
            return false;
        };
        let module = clause.source.as_ref().map(|_| &clause.module);
        let Some(other) = module.and_then(|it| self.files.find(file, it)) else {
            return false;
        };
        let (from, there) = before.origin_of_shown(&other, entry);
        Path::new(&from) == self.old && (there == name || there == self.item.name)
    }

    /// The item as an import from `module` has it.
    pub fn wanted<'w>(&'w self, module: &'w str) -> Wanted<'w> {
        let kind = if self.item.is_default() {
            Kind::Default
        } else {
            Kind::Named
        };
        Wanted {
            kind,
            entry: &self.item.name,
            module,
            is_type: self.item.is_type,
            attributes: "",
            above: "",
        }
    }
}

/// Whether nothing in the file is called `name`, so that an import can be.
fn is_free(source: &Source, name: &str) -> bool {
    let scoping = source.semantic.scoping();
    let unknown = scoping.root_unresolved_references().keys();
    name != "default"
        && !scoping.symbol_names().any(|it| it == name)
        && !unknown.into_iter().any(|it| it.as_str() == name)
}

/// The import of `a` in a file that takes the item by `a.take`.
struct Whole {
    module: String,
    /// Its place, when nothing else goes by it.
    spare: Option<Range<usize>>,
}

/// Writes the item in place of each `a.take`.
fn name_members(source: &Source, file: &Path, route: &Route, edits: &mut Edits) -> Option<Whole> {
    let (text, name) = (source.program.source_text, route.item.exported()?);
    let uses = uses(source, route.files, file, route.old, name);
    let (first, _) = uses.members.split_first()?;
    let local = text[first.clone()].split('.').next()?.trim().to_string();
    let clauses = clauses(source.program);
    let clause = clauses.iter().find(|it| {
        let is_it = |span| local_name(&text[span]) == local;
        !it.is_export && it.namespace.clone().is_some_and(is_it)
    })?;
    let is_spare = uses.members.len() == uses.total && clause.default.is_none();
    for member in uses.members {
        edits.replace(member, &route.item.name);
    }
    Some(Whole {
        module: clause.module.clone(),
        spare: is_spare.then(|| clause.span.clone()),
    })
}

/// `text` of `file` with its imports and re-exports of the item from the new file, and what has
/// changed. `None` when it has none.
pub(super) fn follow(
    text: &str,
    file: &Path,
    route: &Route,
) -> std::result::Result<Option<(String, Vec<String>)>, Problem> {
    let Some(name) = route.item.exported() else {
        return Ok(None);
    };
    let is_it = |entry: &Entry| entry.name == name;
    let (edits, member, notes) = read(text, file, |source| {
        let clauses = clauses(source.program);
        let (mut edits, mut notes) = (Edits::default(), Vec::new());
        let from_old = clauses
            .iter()
            .filter(|it| route.is_from(file, it, route.old));
        for clause in from_old {
            let moved = clause.entries.iter().filter(|it| is_it(it));
            let remark = moved.clone().map(|it| remark(text, &it.span));
            let remark = remark.max_by_key(|it| it.len()).unwrap_or_default();
            let moved: Vec<&str> = moved.map(|it| &text[it.span.clone()]).collect();
            let default = clause.default.clone().filter(|_| name == "default");
            let Some(source) = clause.source.clone() else {
                continue;
            };
            if moved.is_empty() && default.is_none() {
                continue;
            }
            let path = route.files.name(file, route.new, &clause.module, route.old);
            let quote = &text[source.start..source.start + 1];
            let word = if clause.is_export { "export" } else { "import" };
            let stays = clause.namespace.is_some()
                || moved.len() < clause.entries.len()
                || (clause.default.is_some() && default.is_none());
            notes.push(format!("{word}s `{}` from `{path}` now", route.item.name));
            let beside = clauses.iter().filter(|it| {
                !(it.is_export || clause.is_export)
                    && it.is_type == clause.is_type
                    && it.namespace.is_none()
                    && attributes(text, it).is_empty()
                    && route.is_from(file, it, route.new)
            });
            let moved = moved.join(", ");
            let mut beside = beside.map(|it| beside_others(text, it, &moved));
            let beside = beside.find(|it| !it.is_empty() && !moved.is_empty());
            if !stays && (beside.is_none() || default.is_some()) {
                edits.replace(source, format!("{quote}{path}{quote}"));
                continue;
            }
            take_out(text, clause, is_it, default.is_some(), &mut edits);
            let kind = if clause.is_type { " type" } else { "" };
            let end = if text[clause.span.clone()].ends_with(';') {
                ";"
            } else {
                ""
            };
            let mut lines = String::new();
            let gap = format!("{}{}", newline(text), indent(text, clause.span.start));
            let mut line = |names: &str| {
                let line = format!("{word}{kind} {names} from {quote}{path}{quote}{end}");
                lines.push_str(&format!("{gap}{line}"));
            };
            if let Some(local) = default {
                line(&text[local]);
            }
            let behind = text[clause.span.end..line_end(text, clause.span.end)].trim();
            let has_comment =
                behind.is_empty() || behind.starts_with("//") || behind.starts_with("/*");
            match beside {
                _ if moved.is_empty() => {}
                Some(added) => {
                    for (at, it) in added {
                        edits.replace(at..at, with_remark(text, at, it, remark));
                    }
                }
                None => {
                    line(&format!("{{ {moved} }}"));
                    // It would take the rest of the line.
                    lines.push_str(if has_comment { remark } else { "" });
                }
            }
            let at = if has_comment {
                line_end(text, clause.span.end)
            } else {
                clause.span.end
            };
            if !lines.is_empty() {
                edits.replace(at..at, lines);
            }
        }
        let can = is_free(source, &route.item.name);
        let whole = can
            .then(|| name_members(source, file, route, &mut edits))
            .flatten();
        // The import of the item takes the place of the one that nobody needs any more.
        let member = whole.and_then(|whole| {
            let path = route.files.name(file, route.new, &whole.module, route.old);
            notes.push(format!("imports `{}` from `{path}` now", route.item.name));
            let Some(span) = whole.spare else {
                return Some(path);
            };
            let quote = text[span.clone()]
                .find(['"', '\''])
                .map_or("\"", |at| &text[span.start + at..span.start + at + 1]);
            let end = if text[span.clone()].ends_with(';') {
                ";"
            } else {
                ""
            };
            edits.replace(span, route.wanted(&path).statement(quote, end));
            None
        });
        (edits.closed(text), member, notes)
    })?;
    if edits.is_empty() {
        return Ok(None);
    }
    let mut text = edits.apply(text);
    if let Some(path) = member {
        text = with_import(&text, file, &route.wanted(&path));
    }
    Ok(Some((text, notes)))
}

/// `text` of `file` with a line for the item behind the star that showed it.
pub(super) fn show_again(text: &str, file: &Path, route: &Route) -> Option<String> {
    let name = route.item.exported()?;
    let edits = read(text, file, |source| {
        let mut edits = Edits::default();
        for clause in clauses(source.program).iter().filter(|it| it.is_star) {
            let Some(source) = clause.source.clone() else {
                continue;
            };
            if !route.is_from(file, clause, route.old) {
                continue;
            }
            let path = route.files.name(file, route.new, &clause.module, route.old);
            let quote = &text[source.start..source.start + 1];
            let kind = if clause.is_type || route.item.is_type {
                " type"
            } else {
                ""
            };
            let end = if text[clause.span.clone()].ends_with(';') {
                ";"
            } else {
                ""
            };
            let line = format!("export{kind} {{ {name} }} from {quote}{path}{quote}{end}");
            let at = line_end(text, clause.span.end);
            let gap = format!("{}{}", newline(text), indent(text, clause.span.start));
            edits.replace(at..at, format!("{gap}{line}"));
            break;
        }
        edits
    });
    edits
        .ok()
        .filter(|it| !it.is_empty())
        .map(|it| it.apply(text))
}

/// `text` of the new file without its imports of the item, which it declares itself now.
pub(super) fn forget(text: &str, route: &Route, before: &View, called: &str) -> Result<String> {
    let Some(name) = route.item.exported() else {
        return Ok(text.to_string());
    };
    let own = &route.item.name;
    let found = read(text, route.new, |source| {
        let (mut edits, mut shown, mut other) = (Edits::default(), Vec::new(), None);
        let clauses = clauses(source.program);
        for clause in clauses.iter().filter(|it| it.source.is_some()) {
            let is_item = |entry: &str| route.is_item(before, route.new, clause, entry);
            let is_it = |entry: &Entry| is_item(&entry.name);
            let moved: Vec<&Entry> = clause.entries.iter().filter(|it| is_it(it)).collect();
            let default = clause.default.clone().filter(|_| is_item("default"));
            if moved.is_empty() && default.is_none() {
                continue;
            }
            let default_name = default.clone().map(|span| text[span].to_string());
            if clause.is_export {
                // Its own statement shows it by the one name.
                let names = moved.iter().map(|it| it.other.clone());
                shown.extend(names.filter(|it| it != name));
            } else {
                let mut locals = moved.iter().map(|it| it.other.clone()).chain(default_name);
                other = other.or(locals.find(|it| it != own));
            }
            take_out(text, clause, is_it, default.is_some(), &mut edits);
        }
        let whole = name_members(source, route.new, route, &mut edits);
        if let Some(span) = whole.and_then(|it| it.spare) {
            edits.cut(lines_of_import(text, span));
        }
        (edits.closed(text), shown, other)
    });
    let Ok((edits, shown, other)) = found else {
        return Ok(text.to_string());
    };
    if let Some(other) = other {
        bail!("{called} calls `{own}` by the name `{other}`. Give it one name first");
    }
    let mut text = tidy(text, edits.apply(text));
    for other in shown {
        if own == "default" {
            bail!(
                "{called} shows it as `{other}`, and it has no name of its own. Give it one first"
            );
        }
        let names = if &other == own {
            other
        } else {
            format!("{own} as {other}")
        };
        let newline = newline(&text);
        if !text.is_empty() && !text.ends_with('\n') {
            text.push_str(newline);
        }
        text.push_str(&format!("export {{ {names} }};{newline}"));
    }
    Ok(text)
}
