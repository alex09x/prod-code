/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! The changes in the lines of an item that make them right in another file.

use std::collections::BTreeSet;
use std::ops::Range;

use super::bound::local_of;
use super::files::module_path;
use super::members::names_item;
use super::module::Place;
use super::read::{Node, Source, all, around, children, field, fields, names, read, span, targets};
use super::rewrite::Planner;
use super::scope::Use;
use crate::move_polyglot::edits::{Edits, next_line};

impl Planner<'_> {
    /// The text of the old file at `lines`, as the new module has it.
    pub fn code_at(&self, lines: &Range<usize>) -> String {
        let mut edits = Edits::default();
        read(self.text, |source| {
            self.with_paths(source, lines, &mut edits);
            self.with_own_names(source, lines, &mut edits);
            if self.has_quotes {
                self.with_quotes(source, lines, &mut edits);
            }
        });
        for (at, from, to) in self.examples(lines) {
            edits.replace(at..at + from.len(), to);
        }
        let mut code = edits.apply(self.text);
        // Only what is inside has changed.
        let behind = self.text.len() - lines.end;
        code.truncate(code.len() - behind);
        code.split_off(lines.start)
    }

    /// Relative imports in the item go by another folder now, and those of the new module are not
    /// needed there.
    fn with_paths(&self, source: &Source, lines: &Range<usize>, edits: &mut Edits) {
        let files = self.route.files;
        let inside = self.module.imports.iter();
        for import in inside.filter(|it| lines.contains(&it.span.start)) {
            let found = files.find(self.route.old, &import.written);
            let path = found.as_ref().map(|it| it.path());
            let path = path.or_else(|| files.relative_path(self.route.old, &import.written));
            let Some(path) = path else { continue };
            let is_own = found.as_ref().and_then(|it| it.file()) == Some(self.route.new)
                && import
                    .entries
                    .iter()
                    .all(|it| !it.has_alias && it.name == it.local);
            if is_own && import.module.is_some() && !import.is_star {
                if let Some(node) = super::taking::node_of(source, import) {
                    super::taking::take_statement(source, node, edits);
                }
                continue;
            }
            let Some(module) = import.module.clone() else {
                continue;
            };
            if import.written.starts_with('.') {
                let like = (self.route.old, import.written.as_str());
                let name = files.named_like(self.route.new, &path, like);
                if name != import.written {
                    edits.replace(module, name);
                }
            }
        }
    }

    /// `b.other` of the new module `b` is `other` there.
    fn with_own_names(&self, source: &Source, lines: &Range<usize>, edits: &mut Edits) {
        let inside = self.module.uses.iter();
        for it in inside.filter(|it| lines.contains(&it.span.start) && !it.is_quoted) {
            if let Some(name) = self.name_there(&it.name) {
                edits.replace(it.span.start..it.span.start + it.name.len(), name);
                continue;
            }
            if let Some((whole, part)) = self.part_of_new(source, it) {
                edits.replace(span(whole), source.text_of(part));
            }
        }
    }

    /// `shop.b.other` of the new module `shop.b` at `it`, and the `other` of it.
    fn part_of_new<'t>(&self, source: &Source<'t>, it: &Use) -> Option<(Node<'t>, Node<'t>)> {
        let new = module_path(self.route.new);
        let found = self
            .before
            .module_by(self.route.old, &it.name, &it.parts)
            .filter(|(path, count)| *path == new && it.parts.len() > *count);
        let (_, count) = found?;
        let node = source
            .root
            .descendant_for_byte_range(it.span.start, it.span.end);
        let mut outer = node.into_iter().flat_map(around);
        let whole = outer.nth(count).filter(|it| it.kind() == "attribute")?;
        Some((whole, field(whole, "attribute")?))
    }

    /// Says so when the item has something of its own by the name that a thing of the new module has
    /// there: `line = b.line(n)`.
    pub fn tell_own_names(&mut self) {
        let lines = &self.route.item.lines;
        let inside = |at: usize| lines.contains(&at);
        let covered = read(self.text, |source| {
            let uses = self.module.uses.iter();
            let uses = uses.filter(|it| inside(it.span.start) && !it.is_quoted);
            let parts = uses.filter_map(|it| self.part_of_new(source, it));
            let parts: Vec<(Range<usize>, &str)> = parts
                .map(|(whole, part)| (span(whole), source.text_of(part)))
                .collect();
            // Without the `b` of `b.line`, which goes.
            let is_gone = |at: usize| parts.iter().any(|(whole, _)| whole.contains(&at));
            let own = all(source.root).into_iter();
            let own = own.filter(|it| {
                let at = it.start_byte();
                it.kind() == "identifier" && inside(at) && !is_gone(at)
            });
            let own: BTreeSet<&str> = own.flat_map(|it| names(source, it)).collect();
            let covered = parts.iter().filter(|(_, it)| own.contains(it));
            covered
                .map(|(_, it)| it.to_string())
                .collect::<BTreeSet<_>>()
        });
        for name in covered {
            self.problems.push(format!(
                "the item has something else by the name `{name}`, which it uses of {}",
                self.called(self.route.new)
            ));
        }
    }

    /// What the new module calls the thing that the old file has from there as `name`: `line` for
    /// `from .b import line as row`. `None` when the item has that name for something of its own.
    pub fn name_there(&self, name: &str) -> Option<String> {
        let imports = self.module.import_of(name);
        let [(import, entry)] = imports.as_slice() else {
            return None;
        };
        let (files, old) = (self.route.files, self.route.old);
        let is_there = entry.has_alias
            && import.place == Place::Top
            && files.file(old, &import.written).as_deref() == Some(self.route.new);
        let code = &self.text[self.route.item.lines.clone()];
        let mut words = code.split(|c: char| !(c.is_alphanumeric() || c == '_'));
        let is_free = !words.any(|it| it == entry.name);
        (is_there && is_free).then(|| entry.name.clone())
    }

    /// Whether the old file calls the new module `name`.
    pub fn is_new_module(&self, name: &str) -> bool {
        let imports = self.module.import_of(name).into_iter();
        let mut paths = imports.filter_map(|(import, entry)| {
            let is_whole = entry.has_alias || !entry.name.contains('.');
            let path = self.before.module_of(self.route.old, import, entry);
            path.filter(|_| is_whole)
        });
        paths.any(|it| it == module_path(self.route.new))
    }

    /// Puts the annotations in quotes that Python could not read while the new module loads: the old
    /// one has `from __future__ import annotations`.
    fn with_quotes(&self, source: &Source, lines: &Range<usize>, edits: &mut Edits) {
        let item = &self.route.item.name;
        let is_silent = |name: &str| {
            let imports = self.module.import_of(name);
            let is_for_types = |it: &(&_, &_)| {
                let import: &super::module::Import = it.0;
                import.place == Place::Types
            };
            !imports.is_empty() && imports.iter().all(is_for_types)
        };
        let types = all(source.root).into_iter().filter(|it| {
            let is_inner = around(*it).any(|it| it.kind() == "type");
            it.kind() == "type" && !is_inner && lines.contains(&it.start_byte())
        });
        for node in types {
            let text = source.text_of(node);
            let names = names(source, node);
            let is_late = names.contains(item.as_str())
                || names.iter().any(|it| is_silent(it))
                || all(node).iter().any(|it| it.kind() == "|");
            let has_choice = all(node).iter().any(|it| it.kind() == "|");
            let quote = ['"', '\''].into_iter().find(|it| !text.contains(*it));
            match quote.filter(|_| !text.contains('\n')) {
                Some(quote) if is_late => {
                    edits.replace(span(node), format!("{quote}{text}{quote}"));
                }
                // `dict[Literal["a", 'b'], Row]` has room for the quotes around `Row` only.
                None if is_late && !has_choice => {
                    let own = all(node).into_iter().filter(|it| it.kind() == "identifier");
                    let late = own.filter(|it| {
                        let name = source.text_of(*it);
                        is_name(source, *it) && (name == item || is_silent(name))
                    });
                    for it in late {
                        let whole = around(it).take_while(|it| it.kind() == "attribute").last();
                        let whole = whole.unwrap_or(it);
                        edits.replace(span(whole), format!("\"{}\"", source.text_of(whole)));
                    }
                }
                _ => {}
            }
        }
    }

    /// The examples in the text of the item that import it, `>>> from shop.a import take`: where, what,
    /// and what it is now.
    fn examples(&self, lines: &Range<usize>) -> Vec<(usize, String, String)> {
        let (route, text) = (self.route, self.text);
        let (names, new) = (self.names_of_old(), module_path(route.new));
        let mut found = Vec::new();
        let mut at = lines.start;
        while at < lines.end {
            let line = &text[at..next_line(text, at)];
            let code = line.trim_start().strip_prefix(">>> from ");
            let parts = code.and_then(|it| it.split_once(" import "));
            if let Some((module, entries)) = parts {
                let is_old = names.iter().any(|it| it == module);
                if is_old && entries.trim() == route.item.name {
                    let place = at + line.find(module).unwrap_or(0);
                    found.push((place, module.to_string(), route.files.name(&new)));
                }
            }
            at = next_line(text, at);
        }
        found
    }
}

/// Whether `node` is a name, and no part of another thing: `a` of `a.b`.
fn is_name(source: &Source, node: Node) -> bool {
    names(source, node).contains(source.text_of(node))
}

/// Where the text of the module names the item although nothing in its code does, as
/// `"{TAKE}".format(**globals())` can.
pub(super) fn looked_up_at(source: &Source, item: &str, lines: &Range<usize>) -> Option<usize> {
    let nodes = all(source.root);
    let is_outside = |it: &&Node| !lines.contains(&it.start_byte());
    let calls = nodes
        .iter()
        .filter(is_outside)
        .filter(|it| it.kind() == "call");
    let mut calls = calls.filter(|it| {
        let name = field(**it, "function").map_or("", |it| source.text_of(it));
        let is_inside = around(**it).any(|it| it.kind() == "function_definition");
        let is_own = || source.text_of(**it).contains("sys.modules[__name__]");
        name == "globals"
            || (["vars", "locals"].contains(&name) && !is_inside)
            || (name == "getattr" && is_own())
    });
    let call = calls.next()?;
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    // `"handle_" + name` and `f"{name}_page"`
    let is_part = |word: &str| {
        let is_start = word.ends_with('_') && item.starts_with(word);
        let is_end = word.starts_with('_') && item.ends_with(word);
        word == item || (word.len() > 2 && (is_start || is_end))
    };
    let mut texts = nodes.iter().filter(is_outside);
    let is_named = texts.any(|it| {
        let mut words = source.text_of(*it).split(|c| !is_word(c));
        it.kind() == "string" && words.any(is_part)
    });
    // The statement around it is what the import has to come before.
    let statement = around(*call).filter(|it| it.parent().is_some_and(|it| it.kind() == "module"));
    let at = statement
        .last()
        .map_or(call.start_byte(), |it| it.start_byte());
    is_named.then_some(at)
}

/// Where the module goes through all that it has, as with `globals().items()`.
pub(super) fn scanned_at(source: &Source, lines: &Range<usize>) -> Option<usize> {
    let calls = all(source.root).into_iter();
    let mut calls = calls.filter(|it| it.kind() == "call" && !lines.contains(&it.start_byte()));
    let call = calls.find(|it| {
        let name = field(*it, "function").map_or("", |it| source.text_of(it));
        let last = name.rsplit('.').next().unwrap_or(name);
        let given = field(*it, "arguments").map_or("", |it| source.text_of(it));
        if given.contains("sys.modules[__name__]") {
            return ["getmembers", "vars", "dir"].contains(&last);
        }
        let is_inside = around(*it).any(|it| it.kind() == "function_definition");
        let is_whole = given == "()"
            && (name == "globals" || (["vars", "dir", "locals"].contains(&name) && !is_inside));
        let Some(outer) = it.parent().filter(|_| is_whole) else {
            return false;
        };
        let part = field(outer, "attribute").map_or("", |it| source.text_of(it));
        match outer.kind() {
            "attribute" => ["items", "values", "keys", "copy"].contains(&part),
            "for_statement" | "for_in_clause" => field(outer, "right") == Some(*it),
            "argument_list" => true,
            _ => false,
        }
    });
    call.map(|it| it.start_byte())
}

/// Whether a text of a module that loads its names on demand names the item: `{"take": ".a"}` beside
/// `def __getattr__(name)`.
pub(super) fn on_demand(source: &Source, item: &str, old: &str) -> Option<usize> {
    let last = old.rsplit('.').next().unwrap_or(old);
    let texts = all(source.root)
        .into_iter()
        .filter(|it| it.kind() == "string");
    let texts = texts.filter_map(|it| Some((it, super::read::string_text(source, it)?)));
    let texts: Vec<(Node, &str)> = texts.collect();
    let is_old = |text: &str| text.trim_start_matches('.') == last || text == old;
    let has_old = texts.iter().any(|(_, it)| is_old(it));
    let is_item = |text: &str| text == item || names_item(text, item);
    let found = texts.iter().find(|(_, it)| is_item(it)).filter(|_| has_old);
    found.map(|(it, _)| it.start_byte())
}

/// The names of the parameters of the function that `node` declares.
pub(super) fn parameters<'t>(source: &Source<'t>, node: Node<'t>) -> Vec<&'t str> {
    let inside = field(node, "parameters").into_iter().flat_map(children);
    let names = inside.flat_map(|it| match it.kind() {
        "default_parameter" | "typed_default_parameter" => {
            field(it, "name").map(targets).unwrap_or_default()
        }
        "typed_parameter" => children(it)
            .find(|it| it.is_named())
            .map(targets)
            .unwrap_or_default(),
        _ => targets(it),
    });
    names.map(|it| source.text_of(it)).collect()
}

/// The local names of the imports in `node`.
pub(super) fn imported_in<'t>(source: &Source<'t>, node: Node<'t>) -> Vec<&'t str> {
    let imports = all(node)
        .into_iter()
        .filter(|it| it.kind().starts_with("import"));
    let names = imports
        .flat_map(|it| fields(it, "name"))
        .filter_map(local_of);
    names.map(|it| source.text_of(it)).collect()
}
