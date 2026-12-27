/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Adding an import to a Python file, and taking statements and names out of one.

use super::item::with_comments;
use super::known::is_standard;
use super::module::{Import, Module, Place};
use super::read::{Node, Source, all, field, read, statements};
use crate::move_polyglot::edits::{Edits, line_end, line_start, newline};
use crate::move_polyglot::entries::{beside, with_remark};

/// What an import is of. Many projects keep these apart.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub(super) enum Group {
    Future,
    /// It comes with Python.
    Standard,
    /// It is installed.
    Other,
    /// It is a part of the checkout.
    Own,
}

impl Group {
    /// That of the module called `name`, when `is_own` tells which ones the checkout has.
    fn of(name: &str, is_own: &dyn Fn(&str) -> bool) -> Self {
        match name {
            "__future__" => Group::Future,
            name if name.starts_with('.') => Group::Own,
            name if is_standard(name) => Group::Standard,
            name if is_own(name) => Group::Own,
            _ => Group::Other,
        }
    }
}

/// An import that a file needs.
#[derive(Clone, Debug)]
pub(super) struct Wanted<'a> {
    /// The module of `from module import entry`, or none for `import entry`.
    pub module: Option<&'a str>,
    /// `take`, or `take as pull`.
    pub entry: &'a str,
    /// Only annotations have it, so that it can stand in `if TYPE_CHECKING:`.
    pub is_type: bool,
    /// The comment that belongs behind it, `# type: ignore`.
    pub behind: &'a str,
}

impl Wanted<'_> {
    pub fn statement(&self) -> String {
        match self.module {
            Some(module) => format!("from {module} import {}", self.entry),
            None => format!("import {}", self.entry),
        }
    }

    fn line(&self) -> String {
        match self.behind {
            "" => self.statement(),
            comment => format!("{}  {comment}", self.statement()),
        }
    }

    /// The name that the file has by it.
    fn local(&self) -> &str {
        let last = self.entry.split_whitespace().last().unwrap_or(self.entry);
        match self.entry.contains(" as ") {
            true => last,
            false => last.split('.').next().unwrap_or(last),
        }
    }
}

/// `text` with the `wanted` import among those at its top, when it does not have it.
pub(super) fn with_import(text: &str, wanted: &Wanted, is_own: &dyn Fn(&str) -> bool) -> String {
    let edits = read(text, |source| {
        let module = Module::of(source);
        let place = if wanted.is_type {
            Place::Types
        } else {
            Place::Top
        };
        let is_same = |it: &&Import| {
            it.place == place
                && it.module.is_some() == wanted.module.is_some()
                && it.written == wanted.module.unwrap_or_default()
        };
        let entry: Vec<&str> = wanted.entry.split_whitespace().collect();
        let is_there = module.imports.iter().filter(is_same).any(|it| {
            it.is_star && entry == ["*"]
                || it.entries.iter().any(|it| {
                    let local = if it.has_alias { &it.local } else { &it.name };
                    Some(&it.name.as_str()) == entry.first()
                        && Some(&local.as_str()) == entry.last()
                })
        });
        let mut edits = Edits::default();
        if is_there {
            return Some(edits);
        }
        // What needs the name while the module loads has to come behind the import.
        let mut steps = module.steps.iter().filter(|it| it.import.is_none());
        let user = steps.find(|it| it.needs.iter().any(|it| it.name == wanted.local()));
        let user = user.map(|it| it.span.start);
        let is_before = |it: &Import| user.is_none_or(|user| it.span.start < user);
        let mut same = module.imports.iter().filter(is_same);
        let beside = same.find(|it| {
            wanted.module.is_some() && !it.entries.is_empty() && it.written != "__future__"
        });
        if let Some(import) = beside.filter(|it| is_before(it) && wanted.behind.is_empty()) {
            put_beside(text, import, (wanted.entry, ""), &mut edits);
            return Some(edits);
        }
        let line = wanted.line();
        if !wanted.is_type {
            let name = wanted.module.unwrap_or(wanted.entry);
            let group = Group::of(name, is_own);
            let (at, added) = place_of_a_line(source, &line, (group, is_own), user);
            edits.replace(at..at, added);
            return Some(edits);
        }
        // In the block that is there, behind its last statement.
        let block = statements(source.root).into_iter().find(|it| {
            let condition = field(*it, "condition").map_or("", |it| source.text_of(it));
            it.kind() == "if_statement" && condition.rsplit('.').next() == Some("TYPE_CHECKING")
        });
        let last = block.and_then(|it| statements(field(it, "consequence")?).pop());
        let last = last.filter(|it| {
            text[line_start(text, it.start_byte())..it.start_byte()]
                .trim()
                .is_empty()
        })?;
        let indent = &text[line_start(text, last.start_byte())..last.start_byte()];
        let at = line_end(text, last.end_byte());
        edits.replace(at..at, format!("{}{indent}{line}", newline(text)));
        Some(edits)
    });
    if let Some(edits) = edits {
        return edits.apply(text);
    }
    let typing = Wanted {
        module: Some("typing"),
        entry: "TYPE_CHECKING",
        is_type: false,
        behind: "",
    };
    let text = with_import(text, &typing, is_own);
    let (at, added) = read(&text, |source| {
        let nl = newline(source.text);
        let block = format!("if TYPE_CHECKING:{nl}    {}", wanted.line());
        place_of_a_block(source, &block)
    });
    format!("{}{added}{}", &text[..at], &text[at..])
}

/// Puts `entry` behind the others in the list of `import`.
pub(super) fn put_beside(
    text: &str,
    import: &Import,
    (entry, remark): (&str, &str),
    edits: &mut Edits,
) {
    let spans: Vec<_> = import.entries.iter().map(|it| it.span.clone()).collect();
    let end = import.span.end;
    match spans.last() {
        // The line goes on by a sign at its end, or not at all.
        Some(last) if !text[..end].ends_with(')') => {
            edits.replace(last.end..last.end, format!(", {entry}"));
        }
        _ => {
            for (at, added) in beside(text, &spans, end - 1, entry) {
                edits.replace(at..at, with_remark(text, at, added, remark));
            }
        }
    }
}

pub(super) fn is_import(statement: &Node) -> bool {
    let kinds = [
        "import_statement",
        "import_from_statement",
        "future_import_statement",
    ];
    kinds.contains(&statement.kind())
}

fn is_declaration(statement: &Node) -> bool {
    matches!(
        statement.kind(),
        "function_definition" | "class_definition" | "decorated_definition"
    )
}

/// Whether `statement` is only a text.
pub(super) fn is_text(statement: &Node) -> bool {
    let inner = statement
        .named_child(0)
        .filter(|_| statement.named_child_count() == 1);
    let inner = std::iter::successors(inner, |it| {
        let is_open = it.kind() == "parenthesized_expression";
        it.named_child(0).filter(|_| is_open)
    });
    let text = inner.last().map_or("", |it| it.kind());
    statement.kind() == "expression_statement" && matches!(text, "string" | "concatenated_string")
}

/// What has to run before the modules of a project are loaded: `sys.path.insert(…)`.
fn prepares(source: &Source, statement: &Node) -> bool {
    let calls = [
        "sys.path.insert",
        "sys.path.append",
        "sys.path.extend",
        "addsitedir",
        "os.environ.setdefault",
        "os.environ.update",
        "load_dotenv",
        "django.setup",
        "matplotlib.use",
        "basicConfig",
    ];
    let is_one = |it: Node| {
        let text = |name: &str| field(it, name).map_or("", |it| &source.text[it.byte_range()]);
        match it.kind() {
            "call" => calls.iter().any(|name| text("function").ends_with(name)),
            "assignment" | "augmented_assignment" => {
                let left = text("left");
                left.starts_with("os.environ[") || left.starts_with("sys.path")
            }
            _ => false,
        }
    };
    let is_other = is_import(statement) || is_declaration(statement);
    !is_other && all(*statement).into_iter().any(is_one)
}

/// The module of an import statement, `.c` of `from .c import x`.
fn module_in(source: &Source, statement: Node) -> String {
    if statement.kind() == "future_import_statement" {
        return "__future__".to_string();
    }
    let module = field(statement, "module_name").or_else(|| field(statement, "name"));
    let name = module.map_or("", |it| source.text_of(it));
    name.split_whitespace().next().unwrap_or(name).to_string()
}

/// Where a new `line` with an import of this group goes, with its line breaks: beside the others of
/// its group at the top, in front of the code at `user` that needs it, and behind what has to run
/// before.
pub(super) fn place_of_a_line(
    source: &Source,
    line: &str,
    (group, is_own): (Group, &dyn Fn(&str) -> bool),
    user: Option<usize>,
) -> (usize, String) {
    let (text, nl) = (source.text, newline(source.text));
    let body = statements(source.root);
    let is_before = |it: &&Node| user.is_none_or(|user| it.start_byte() < user);
    let top = body.iter().take_while(|it| !is_declaration(it));
    let top: Vec<Node> = top.filter(is_before).copied().collect();
    let first = top
        .iter()
        .rposition(|it| group > Group::Standard && prepares(source, it));
    let imports = top[first.map_or(0, |it| it + 1)..]
        .iter()
        .filter(|it| is_import(it));
    let imports: Vec<(Group, Node)> = imports
        .map(|it| (Group::of(&module_in(source, *it), is_own), *it))
        .collect();
    let behind = |node: &Node, gap: &str| {
        // `"doc"; value = f()`: the rest of the line can need it.
        let end = line_end(text, node.end_byte());
        let rest = text[node.end_byte()..end].trim_start().strip_prefix(';');
        let rest = rest.filter(|it| !it.trim().is_empty() && !it.trim().starts_with('#'));
        match rest.filter(|_| !line.contains('\n')) {
            Some(rest) => (end - rest.len(), format!(" {line};")),
            None => (end, format!("{nl}{gap}{line}")),
        }
    };
    let is_sorted = imports.is_sorted_by(|(a, _), (b, _)| a <= b);
    let same = imports.iter().rfind(|(it, _)| *it == group || !is_sorted);
    if let Some((_, last)) = same {
        return behind(last, "");
    }
    // Whether a blank line stands between two groups here.
    let is_apart = |(one, other): (&(Group, Node), &(Group, Node))| {
        text[one.1.end_byte()..other.1.start_byte()]
            .matches('\n')
            .count()
            > 1
    };
    let mut pairs = imports.iter().zip(imports.iter().skip(1));
    let is_close = pairs.any(|(one, other)| one.0 != other.0 && !is_apart((one, other)));
    let gap = if is_close { "" } else { nl };
    if let Some((_, last)) = imports.iter().rfind(|(it, _)| *it < group) {
        return behind(last, gap);
    }
    if let Some((_, next)) = imports.first() {
        let at = with_comments(source, next.start_byte());
        return (at, format!("{line}{nl}{gap}"));
    }
    if let Some(before) = first {
        return behind(&top[before], nl);
    }
    if let Some(doc) = body.first().filter(|it| is_text(it)) {
        let (at, added) = behind(doc, nl);
        let next = body.get(1).filter(|_| added.starts_with(nl));
        return (at, added + &missing_blanks(source, at, next));
    }
    match body.first() {
        Some(first) => {
            let at = with_comments(source, first.start_byte());
            (at, format!("{line}{nl}{}", nl.repeat(blank_lines(first))))
        }
        None => {
            let gap = if text.is_empty() || text.ends_with('\n') {
                ""
            } else {
                nl
            };
            (text.len(), format!("{gap}{line}{nl}"))
        }
    }
}

/// The line breaks that are missing between what comes to `at` and the `next` statement.
fn missing_blanks(source: &Source, at: usize, next: Option<&Node>) -> String {
    let behind = next.map_or("", |it| {
        &source.text[at..with_comments(source, it.start_byte())]
    });
    let there = behind.matches('\n').count().saturating_sub(1);
    let missing = next.map_or(0, blank_lines).saturating_sub(there);
    newline(source.text).repeat(missing)
}

/// Where a block of several lines goes: behind the imports at the top.
pub(super) fn place_of_a_block(source: &Source, block: &str) -> (usize, String) {
    let (text, nl) = (source.text, newline(source.text));
    let body = statements(source.root);
    let top = body.iter().take_while(|it| !is_declaration(it));
    let last = top.filter(|it| is_import(it)).last();
    let last = last.or(body.first().filter(|it| is_text(it)));
    let Some(last) = last else {
        let none = |_: &str| false;
        return place_of_a_line(source, block, (Group::Own, &none), None);
    };
    let at = line_end(text, last.end_byte());
    let next = body.iter().find(|it| it.start_byte() > last.start_byte());
    (
        at,
        format!("{nl}{nl}{block}") + &missing_blanks(source, at, next),
    )
}

/// How many blank lines stand around a statement at the top of a module.
pub(super) fn blank_lines(statement: &Node) -> usize {
    match statement.kind() {
        "function_definition" | "class_definition" | "decorated_definition" => 2,
        _ => 1,
    }
}
