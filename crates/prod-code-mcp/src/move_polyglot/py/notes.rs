/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a move leaves as it is although it has to do with the item, for the one who reads the answer.

use std::path::{Path, PathBuf};

use super::code::scanned_at;
use super::files::module_path;
use super::members::{by_text, end_of_old, module_at, names_item};
use super::read::{Node, all, around, field, read, string_text};
use super::rewrite::Planner;
use super::steps::dotted;
use crate::move_polyglot::edits::text_in;

/// The longest settings that are read.
const MAX_SETTINGS: u64 = 1 << 20;

/// Where `text` imports `item` from a module by one of its `names`, and by which one.
pub(super) fn imported_in<'n>(
    text: &str,
    names: &'n [String],
    item: &str,
) -> Option<(usize, &'n str)> {
    // The longest name is the last one, `src.shop.a` behind `shop.a`.
    names.iter().rev().find_map(|name| {
        let import = format!("from {name} import ");
        let mut places = text.match_indices(&import);
        places.find_map(|(at, _)| {
            let rest = &text[at + import.len()..];
            let end = if rest.starts_with('(') { ')' } else { '\n' };
            let list = rest.split(end).next().unwrap_or(rest);
            let mut words = list.split(|c: char| !(c.is_alphanumeric() || c == '_'));
            words.any(|it| it == item).then_some((at, name.as_str()))
        })
    })
}

/// The nodes of `shop.a` around that of `shop`.
fn around_of(node: Node) -> impl Iterator<Item = Node> {
    let mut inner = node;
    around(node).take_while(move |it| {
        let is_part = it.kind() == "attribute" && field(*it, "object") == Some(inner);
        inner = *it;
        is_part
    })
}

/// Whether code reads annotations as they are, and would take a text for a type.
fn reads_types(text: &str) -> bool {
    let words = ["__annotations__", ".annotation"];
    let has_fields = text.contains("fields(") && text.contains(".type");
    has_fields || words.iter().any(|it| text.contains(it))
}

impl Planner<'_> {
    /// The absolute names that the old module can have, the shortest one first.
    pub fn names_of_old(&self) -> Vec<String> {
        let path = module_path(self.route.old);
        let starts = path.ancestors().skip(1);
        let starts = starts.take_while(|it| it.starts_with(self.root));
        let names = starts.filter_map(|it| self.route.files.name_from(it, &path));
        names.collect()
    }

    /// `main.py:3:4` for the place `at` in `text` of `file`.
    pub fn place_in(&self, file: &Path, text: &str, at: usize) -> String {
        let (line, column) = crate::signature::position_at(text, at).unwrap_or_default();
        format!("{}:{line}:{column}", self.called(file))
    }

    /// Notes of the imports of the item that stand in a text, as in
    /// `python -c "from shop.a import take"`.
    pub fn in_texts(&mut self) {
        if self.route.is_kept {
            return;
        }
        let (route, names) = (self.route, self.names_of_old());
        let mut files = std::mem::take(&mut self.with_code);
        files.extend([route.old, route.new].map(Path::to_path_buf));
        for file in files {
            let text = self.before.text(&file);
            let is_moved = |at: usize| file == route.old && route.item.lines.contains(&at);
            let found = read(&text, |source| {
                let texts = all(source.root).into_iter();
                let mut texts =
                    texts.filter(|it| it.kind() == "string" && !is_moved(it.start_byte()));
                texts.find_map(|it| {
                    let (at, name) = imported_in(source.text_of(it), &names, &route.item.name)?;
                    Some((it.start_byte() + at, name))
                })
            });
            if let Some((at, name)) = found {
                self.notes.push(format!(
                    "{} imports `{name}.{}` in a text, and is not changed",
                    self.place_in(&file, &text, at),
                    route.item.name
                ));
            }
        }
    }

    /// Notes of the files that can have the item by the module itself, in a way that nobody can follow.
    pub fn by_module(&mut self, around: &[PathBuf]) {
        if self.route.is_kept {
            return;
        }
        let lines = &self.route.item.lines;
        if let Some(at) = read(self.text, |source| scanned_at(source, lines)) {
            self.notes.push(format!(
                "{} goes through all that the module has, and no longer finds the item there",
                self.place_in(self.route.old, self.text, at)
            ));
        }
        for file in around {
            let found = self.by_object(file).or_else(|| self.as_a_whole(file));
            self.notes.extend(found);
        }
    }

    /// A use by an object that has the old module: `self.a.take()`.
    fn by_object(&self, file: &Path) -> Option<String> {
        let (item, old) = (&self.route.item.name, self.route.old);
        let module = self.before.module(file);
        let imports = module.imports.iter();
        let entries = imports.flat_map(|it| it.entries.iter().map(move |entry| (it, entry)));
        let is_old = |(import, entry): &(&_, &_)| {
            self.before.module_of(file, import, entry) == Some(module_path(old))
        };
        let locals = entries.filter(is_old).map(|(_, it)| it.local.as_str());
        let locals: Vec<&str> = locals.collect();
        let text = self.before.text(file);
        let (at, local) = read(&text, |source| {
            let uses = all(source.root).into_iter();
            let mut uses = uses.filter(|it| it.kind() == "attribute" && !locals.is_empty());
            uses.find_map(|it| {
                let names = dotted(source, it)?;
                let [.., _, local, last] = names.as_slice() else {
                    return None;
                };
                let is_one = last == item && locals.contains(&local.as_str());
                // `shop.a.take`, which is followed.
                let known = self.before.member(file, &names[0], &names[1..]);
                let is_open = is_one && known.is_none_or(|(it, _)| it != old);
                is_open.then(|| (it.start_byte(), local.clone()))
            })
        })?;
        Some(format!(
            "{} can mean the item, as {} is `{local}` in the file, and is not changed",
            self.place_in(file, &text, at),
            self.called(old)
        ))
    }

    /// A use of the old module as a whole: `getattr(a, name)` and `load(a)`. What is done with it
    /// there can look for the item.
    fn as_a_whole(&self, file: &Path) -> Option<String> {
        let old = self.route.old;
        let module = self.before.module(file);
        let text = self.before.text(file);
        let at = read(&text, |source| {
            let mut uses = module.uses.iter().filter(|it| !it.is_type);
            uses.find_map(|it| {
                let node = source
                    .root
                    .descendant_for_byte_range(it.span.start, it.span.end)?;
                let whole = [std::slice::from_ref(&it.name), it.parts.as_slice()].concat();
                let of = (self.before, file, &*module);
                let (path, ..) = module_at(of, source, (node, &whole.join(".")))?;
                // `getattr(a, "other")` says what it looks for.
                let last = std::iter::once(node).chain(around_of(node)).last()?;
                let next = last.next_named_sibling();
                let is_plain = next.is_some_and(|it| string_text(source, it).is_some());
                (path == old && !is_plain).then_some(it.span.start)
            })
        })?;
        Some(format!(
            "{} uses {} as a whole, and can look for the item there",
            self.place_in(file, &text, at),
            self.called(old)
        ))
    }

    /// Says so when code reads the annotations of the item, which are texts in the new file.
    pub fn read_types(&mut self, around: &[PathBuf]) {
        let (item, old, new) = (self.route.item, self.route.old, self.route.new);
        let is_late = |file: &Path| self.before.module(file).has_late_types;
        if !item.is_typed || is_late(old) || !is_late(new) {
            return;
        }
        let mut files = around.iter().map(PathBuf::as_path).chain([old, new]);
        if let Some(reader) = files.find(|it| reads_types(&self.before.text(it))) {
            self.notes.push(format!(
                "the annotations of `{}` are texts in {}, which has `from __future__ import \
                 annotations`, and {} reads annotations",
                item.name,
                self.called(new),
                self.called(reader)
            ));
        }
    }

    /// Notes of the tests that put something in the place of a name that the item needs. They do that
    /// in the old module, and the item goes by the new one.
    pub fn patches(&mut self, around: &[PathBuf]) {
        let old = self.called(self.route.old);
        for file in around {
            let module = self.before.module(file);
            let text = self.before.text(file);
            let mut places: Vec<(usize, &str)> = Vec::new();
            for name in self.route.item.needs.keys() {
                let is_followed = self.route.follows.contains(name) && !self.route.is_kept;
                let texts = module
                    .texts
                    .iter()
                    .filter(|it| !(is_followed && it.is_path));
                let named = texts.filter(|it| {
                    let end = end_of_old(self.route.files, self.route.old, file, &it.text);
                    end.is_some_and(|end| names_item(&it.text[end..], name))
                });
                places.extend(named.map(|it| (it.at, name.as_str())));
                read(&text, |source| {
                    let calls = by_text(source, name).into_iter().filter(|(node, _)| {
                        let object = source.text_of(*node);
                        let of = (self.before, file.as_path(), &*module);
                        let found = module_at(of, source, (*node, object));
                        found.is_some_and(|(it, ..)| it == self.route.old)
                    });
                    places.extend(calls.map(|(_, at)| (at, name.as_str())));
                });
            }
            for (at, name) in places {
                let place = crate::signature::position_at(&text, at).unwrap_or_default();
                self.notes.push(format!(
                    "{}:{}:{} replaces `{name}` of {old}, and `{}` takes it from {} now",
                    self.called(file),
                    place.0,
                    place.1,
                    self.route.item.name,
                    self.called(self.route.new)
                ));
            }
        }
    }

    /// Notes of the files that name the old module in a text of its own, and the item elsewhere:
    /// `patch.multiple("shop.a", take=…)` and `import_module("shop.a").take()`.
    pub fn in_two_parts(&mut self, around: &[PathBuf]) {
        if self.route.is_kept {
            return;
        }
        let (item, old) = (&self.route.item.name, self.route.old);
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        for file in around {
            let module = self.before.module(file);
            let mut texts = module.texts.iter();
            let whole = texts.find(|it| {
                end_of_old(self.route.files, old, file, &it.text) == Some(it.text.len())
            });
            let Some(whole) = whole else { continue };
            let text = self.before.text(file);
            let words = [
                format!("{item}="),
                format!(".{item}"),
                format!("\"{item}\""),
            ];
            let mut places = words.iter().filter_map(|it| {
                let mut found = text
                    .match_indices(it.as_str())
                    .map(|(at, _)| (at, it.len()));
                found.find(|(at, len)| {
                    let before = text[..*at].chars().next_back();
                    let behind = text[at + len..].chars().next();
                    (it.starts_with('.') || !before.is_some_and(is_word))
                        && (it.ends_with('=') || !behind.is_some_and(is_word))
                })
            });
            let Some((at, _)) = places.next() else {
                continue;
            };
            let place = crate::signature::position_at(&text, at).unwrap_or_default();
            self.notes.push(format!(
                "{}:{}:{} can mean the item, as the file names \"{}\", and is not changed",
                self.called(file),
                place.0,
                place.1,
                whole.text
            ));
        }
    }

    /// Notes of the settings that name the item, `shop.a:take`. A command started from there would
    /// not find it any more.
    pub fn in_settings(&mut self, settings: &[PathBuf]) {
        if self.route.is_kept {
            return;
        }
        let (item, names) = (&self.route.item.name, self.names_of_old());
        let is_part = |c: char| c.is_alphanumeric() || c == '_';
        for file in settings {
            let is_short = file.metadata().is_ok_and(|it| it.len() < MAX_SETTINGS);
            let text = if is_short { text_in(file) } else { continue };
            for (index, line) in text.unwrap_or_default().lines().enumerate() {
                // The longest name is the last one, `src.shop.a` behind `shop.a`.
                let found = names.iter().rev().flat_map(|name| {
                    let signs = if name.contains('.') { ":." } else { ":" };
                    signs.chars().map(move |sign| format!("{name}{sign}{item}"))
                });
                // The cells of a notebook are code.
                let is_notebook = file.extension().is_some_and(|it| it == "ipynb");
                let imported = imported_in(line, &names, item).filter(|_| is_notebook);
                if let Some((_, name)) = imported {
                    self.notes.push(format!(
                        "{}:{} imports `{name}.{item}`, and is not changed",
                        self.called(file),
                        index + 1
                    ));
                    continue;
                }
                let mut found = found.filter(|whole| {
                    line.match_indices(whole.as_str()).any(|(at, _)| {
                        let (before, behind) = (&line[..at], &line[at + whole.len()..]);
                        !before.ends_with(|c: char| is_part(c) || c == '.')
                            && !behind.starts_with(is_part)
                    })
                });
                if let Some(whole) = found.next() {
                    self.notes.push(format!(
                        "{}:{} names `{whole}`, and is not changed",
                        self.called(file),
                        index + 1
                    ));
                }
            }
        }
    }
}
