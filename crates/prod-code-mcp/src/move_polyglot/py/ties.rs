/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! What ties an item to its module besides the names in the code: a table that the module fills, a
//! route that it registers, a fixture that pytest finds by its file.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};

use super::code::{looked_up_at, parameters};
use super::files::folder;
use super::item::Item;
use super::loading::loaded_by;
use super::module::Module;
use super::read::{Node, Source, all, children, declared, field, read, span, statements};
use super::steps::{Act, dotted};
use super::view::View;

/// Where the code of the module fills the item or hangs something on it while it loads:
/// `PRICES["tea"] = 3` and `@app.route("/")`. When the item knows the classes that are made of it
/// (`is_known`), each of these does.
///
/// It is called `name` there, and `lines` are its own.
pub(super) fn filled_at(
    source: &Source,
    module: &Module,
    (name, lines): (&str, &Range<usize>),
    is_known: bool,
) -> Option<usize> {
    let is_here = |at: usize| lines.contains(&at);
    let outside = module
        .steps
        .iter()
        .filter(|it| !it.is_main && !is_here(it.span.start));
    let mut steps = outside.filter(|step| {
        let node = source
            .root
            .descendant_for_byte_range(step.span.start, step.span.end);
        // The largest one with that place is the statement.
        let same = std::iter::successors(node, |it| {
            it.parent().filter(|outer| span(*outer) == step.span)
        });
        let Some(node) = same.last() else {
            return false;
        };
        let inside = all(node);
        let within = |at: usize, kind: &str, part: &str| {
            let mut nodes = inside.iter().filter(|it| it.kind() == kind);
            nodes.any(|it| {
                let part = if part.is_empty() {
                    Some(*it)
                } else {
                    field(*it, part)
                };
                part.is_some_and(|it| span(it).contains(&at))
            })
        };
        let is_call = {
            let mut parts = children(node);
            node.kind() == "expression_statement" && parts.any(|it| it.kind() == "call")
        };
        let is_print = source.text_of(node).starts_with("print(");
        step.needs.iter().any(|need| {
            let is_part = !need.parts.is_empty();
            if need.name == name {
                return (is_known
                    && !is_part
                    && within(need.at, "class_definition", "superclasses"))
                    || (is_part && within(need.at, "decorator", ""))
                    || within(need.at, "assignment", "left")
                    || within(need.at, "augmented_assignment", "left")
                    || (is_call && is_part && need.is_called)
                    || (is_call
                        && !is_print
                        && !need.is_called
                        && within(need.at, "call", "arguments"));
            }
            // `_init()`, which does it.
            let body = module.bodies.functions.get(&need.name);
            let mut acts = body
                .filter(|_| need.is_called && is_call)
                .into_iter()
                .flatten();
            acts.any(|it| matches!(it, Act::Need(it) if it.name == name && !it.is_called))
        })
    });
    steps.next().map(|it| it.span.start)
}

/// The decorators of installed packages that note a function somewhere.
const NOTED: [&str; 12] = [
    "receiver",
    "register",
    "shared_task",
    "task",
    "listens_for",
    "event",
    "route",
    "command",
    "on_event",
    "hookimpl",
    "handler",
    "subscriber",
];

/// The classes of installed packages that know the ones below them.
const KNOWING: [&str; 3] = ["Model", "DeclarativeBase", "Document"];

/// The names in each decorator of the statement `node`: `app` and `route` of `@app.route("/")`.
fn decorators(source: &Source, node: Node) -> Vec<Vec<String>> {
    let decorators = children(node).filter(|it| it.kind() == "decorator");
    let names = decorators.filter_map(|it| {
        let inner = children(it).find(|it| it.is_named())?;
        dotted(source, field(inner, "function").unwrap_or(inner))
    });
    names.collect()
}

/// What notes the item and has noted something above it, with the name of that: `app` and `index`.
pub(super) fn noted_above(
    (view, file): (&View, &Path),
    source: &Source,
    item: &Item,
) -> Option<(String, String)> {
    let body = statements(source.root);
    let own = body
        .iter()
        .find(|it| item.lines.contains(&it.start_byte()))?;
    let own = decorators(source, *own).into_iter();
    let own: Vec<_> = own.filter(|it| notes(view, file, it)).collect();
    let mut above = body.iter().filter(|it| it.start_byte() < item.lines.start);
    above.find_map(|it| {
        let same = decorators(source, *it).into_iter();
        let mut same = same.filter(|it| own.iter().any(|own| own[0] == it[0]));
        let name = field(declared(*it)?, "name")?;
        Some((
            same.next()?.swap_remove(0),
            source.text_of(name).to_string(),
        ))
    })
}

/// Whether something else gets to know the item when its module loads: `@app.route("/")`, a table of
/// a database, a plug-in. With `has_subclasses` some code asks a class for those below it.
pub(super) fn registers(
    (view, file): (&View, &Path),
    source: &Source,
    item: &Item,
    has_subclasses: bool,
) -> bool {
    let body = statements(source.root).into_iter();
    let mut nodes = body.filter(|it| item.lines.contains(&it.start_byte()));
    nodes.any(|node| {
        let mut decorators = decorators(source, node).into_iter();
        let class = declared(node).filter(|it| it.kind() == "class_definition");
        let bases = class.and_then(|it| field(it, "superclasses"));
        let mut bases = bases.into_iter().flat_map(children);
        let is_known = |names: Vec<String>| {
            let is_own = || view.declared(file, &names[0], &names[1..]).is_some();
            (has_subclasses && is_own()) || knows(view, file, &names, 0)
        };
        decorators.any(|it| notes(view, file, &it))
            || bases.any(|it| dotted(source, it).is_some_and(is_known))
    })
}

/// Whether the decorator called `names` notes what it gets.
fn notes(view: &View, file: &Path, names: &[String]) -> bool {
    let Some((name, parts)) = names.split_first() else {
        return false;
    };
    let last = names.last().unwrap_or(name);
    match view.declared(file, name, parts) {
        // `app.route` of an object of the checkout.
        Some((_, _, rest)) if !rest.is_empty() => true,
        Some((file, name, _)) => {
            let text = view.text(&file);
            read(&text, |source| {
                let mut body = statements(source.root).into_iter().filter_map(declared);
                let own =
                    body.find(|it| field(*it, "name").is_some_and(|it| source.text_of(it) == name));
                let text = own.map_or("", |it| source.text_of(it));
                let words = [
                    ".append(",
                    ".add(",
                    ".setdefault(",
                    ".update(",
                    ".register(",
                ];
                words.iter().any(|it| text.contains(it)) || text.contains("] = ")
            })
        }
        None => NOTED.contains(&last.as_str()),
    }
}

/// Whether the class called `names` gets to know the classes that are made of it.
pub(super) fn knows(view: &View, file: &Path, names: &[String], depth: usize) -> bool {
    let Some((name, parts)) = names.split_first().filter(|_| depth < 10) else {
        return false;
    };
    let is_known = names
        .last()
        .is_some_and(|it| KNOWING.contains(&it.as_str()));
    let Some((file, name, rest)) = view.declared(file, name, parts) else {
        return is_known;
    };
    let module = view.module(&file);
    // `Base = declarative_base()` and `db.Model`
    if module.bodies.objects.contains_key(&name) || !rest.is_empty() {
        return true;
    }
    let own = format!("{name}.__init_subclass__");
    let mut bases = module.bodies.bases.get(&name).into_iter().flatten();
    module.bodies.functions.contains_key(&own) || bases.any(|it| knows(view, &file, it, depth + 1))
}

/// Why the old module has to go on having the item although its code does not name it, with the place
/// that needs it.
pub(super) fn needed_by_name(
    source: &Source,
    (file, new): (&Path, &Path),
    item: &Item,
    plugins: &BTreeSet<PathBuf>,
) -> Option<usize> {
    let is_fixture = |node: Node| {
        let mut decorators = children(node).filter(|it| it.kind() == "decorator");
        decorators.any(|it| source.text_of(it).contains("fixture"))
    };
    let body = statements(source.root);
    let own = body.iter().find(|it| item.lines.contains(&it.start_byte()));
    let is_hook = item.name.starts_with("pytest_");
    if is_hook || own.is_some_and(|it| is_fixture(*it)) {
        // Pytest finds a fixture and a hook by the file in which it stands, and one in the
        // `conftest.py` of the folder or of one above without an import.
        if new.ends_with("conftest.py") && file.starts_with(folder(new)) {
            return None;
        }
        let is_shared = file.ends_with("conftest.py") || plugins.contains(file);
        let mut others = body
            .iter()
            .filter(|it| !item.lines.contains(&it.start_byte()));
        let user = others.find(|it| {
            declared(**it).is_some_and(|it| parameters(source, it).contains(&item.name.as_str()))
        });
        let at = user.map(|it| it.start_byte());
        return at.or(is_shared.then_some(source.text.len()));
    }
    looked_up_at(source, &item.name, &item.lines)
}

/// The fixtures of the old module that a test or a fixture takes, which pytest would not find beside
/// the new module.
pub(super) fn fixtures_of(source: &Source, file: &Path, item: &Item) -> Vec<String> {
    let body = statements(source.root);
    let is_fixture = |node: &&Node| {
        let mut decorators = children(**node).filter(|it| it.kind() == "decorator");
        decorators.any(|it| source.text_of(it).contains("fixture"))
    };
    let own = body.iter().find(|it| item.lines.contains(&it.start_byte()));
    let own = own.filter(|it| item.name.starts_with("test") || is_fixture(it));
    let node = own.and_then(|it| declared(*it));
    let wanted = node.map(|it| parameters(source, it)).unwrap_or_default();
    if file.ends_with("conftest.py") {
        return Vec::new();
    }
    let names = body.iter().filter(is_fixture).filter_map(|it| {
        let name = field(declared(*it)?, "name")?;
        Some(source.text_of(name))
    });
    let names = names.filter(|it| wanted.contains(it) && *it != item.name);
    names.map(String::from).collect()
}

/// The ones of `files` that load `module` in the one view and do not load `other` in the other one.
pub(super) fn losing(
    files: &BTreeSet<PathBuf>,
    (before, module): (&View, &Path),
    (after, other): (&View, &Path),
) -> Vec<PathBuf> {
    let files = files.iter().filter(|it| *it != module && *it != other);
    let users = files.filter(|it| loaded_by(before, it).contains(module));
    let lost = users.filter(|it| !loaded_by(after, it).contains(other));
    lost.cloned().collect()
}
