/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The names that each module in a Rust file has, and the ones that it shows by a star.

use crate::move_item::rust_syntax::range;
use ra_ap_syntax::ast::{HasAttrs, HasName, HasVisibility, StructKind};
use ra_ap_syntax::{AstNode, Edition, SourceFile, SyntaxNode, ast};
use std::ops::Range;

/// The kinds of names. Those of different kinds can be the same: a module `take` and a function.
pub(super) const TYPE: u8 = 1;
const VALUE: u8 = 2;
const MACRO: u8 = 4;

/// The kinds of names that a declaration takes.
pub(super) fn kinds(item: &ast::Item) -> u8 {
    match item {
        ast::Item::Fn(_) | ast::Item::Const(_) | ast::Item::Static(_) => VALUE,
        ast::Item::Struct(it) => match it.kind() {
            StructKind::Record(_) => TYPE,
            _ => TYPE | VALUE,
        },
        ast::Item::Enum(_)
        | ast::Item::Union(_)
        | ast::Item::Trait(_)
        | ast::Item::TypeAlias(_)
        | ast::Item::Module(_)
        | ast::Item::ExternCrate(_) => TYPE,
        ast::Item::MacroRules(_) | ast::Item::MacroDef(_) => MACRO,
        _ => 0,
    }
}

/// `#[cfg(unix)]` and the other attributes in front of `item`, without comments.
pub(super) fn attributes(item: &impl HasAttrs) -> Vec<String> {
    let attributes = item.attrs();
    attributes
        .map(|it| it.syntax().text().to_string())
        .collect()
}

pub(super) fn is_condition(attribute: &str) -> bool {
    let inside = attribute.trim_start_matches(['#', '[', ' ']);
    inside.starts_with("cfg") && !inside.starts_with("cfg_attr")
}

/// A path as it is written, `a::b`, with the module that it stands in.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Path {
    /// `crate::m::a::b`, when it can be one of this crate.
    pub own: Option<String>,
    /// `::a::b`, when it can start with another crate.
    pub other: Option<String>,
}

impl Path {
    fn new(parts: &[String], is_global: bool, within: &[String], edition: Edition) -> Self {
        let supers = parts.iter().take_while(|it| *it == "super").count();
        let first = parts.first().map(String::as_str);
        let is_old = edition == Edition::Edition2015;
        let (above, rest) = match first {
            Some("crate") => (0, 1),
            Some("self") => (within.len(), 1),
            Some("super") => (within.len().saturating_sub(supers), supers),
            // It goes from the crate on, as all did in the first edition.
            _ if is_old => (0, 0),
            _ => (within.len(), 0),
        };
        let is_from_here = matches!(first, Some("crate" | "self" | "super"));
        let own = (is_from_here || is_old || !is_global).then(|| {
            let mut own = vec!["crate"];
            own.extend(within[..above].iter().map(String::as_str));
            own.extend(parts[rest..].iter().map(String::as_str));
            own.join("::")
        });
        Self {
            own,
            other: (!is_from_here).then(|| format!("::{}", parts.join("::"))),
        }
    }

    /// The path of what is `below` it here, `::take`.
    pub fn with(&self, below: &str) -> Self {
        let with = |path: &Option<String>| Some(format!("{}{below}", path.as_deref()?));
        Self {
            own: with(&self.own),
            other: with(&self.other),
        }
    }

    /// The path without its last name.
    pub fn parent(&self) -> Self {
        let parent = |path: &Option<String>| {
            let (parent, _) = path.as_deref()?.rsplit_once("::")?;
            (!parent.is_empty()).then(|| parent.to_string())
        };
        Self {
            own: parent(&self.own),
            other: parent(&self.other),
        }
    }

    pub fn is(&self, path: &str) -> bool {
        let mut both = [&self.own, &self.other].into_iter();
        both.any(|it| it.as_deref() == Some(path))
    }
}

/// A `use` of a star, or of one name.
pub(super) struct Use {
    /// The module of the star, or the item.
    pub path: Path,
    /// The name that it gets here. A star has none.
    pub local: Option<String>,
    /// That of the whole statement, from its attributes to the `;`, without comments above it.
    pub span: Range<usize>,
    /// Where its visibility starts, or the word `use` when it has none.
    pub visibility_at: usize,
    /// Where the word `use` is.
    pub word: usize,
    pub attributes: Vec<String>,
    /// `pub`, or `pub(crate)`.
    pub visibility: Option<String>,
    /// The statement has nothing else.
    pub is_alone: bool,
}

/// An item in a module.
pub(super) struct Named {
    pub name: String,
    pub kinds: u8,
    pub attributes: Vec<String>,
}

/// What a file has in one of its modules.
pub(super) struct Scope {
    /// The path of the module from the crate on, without that.
    pub module: Vec<String>,
    pub uses: Vec<Use>,
    pub items: Vec<Named>,
}

fn parts_of(path: &ast::Path) -> Vec<String> {
    let segments = path.syntax().descendants();
    let segments = segments.filter_map(ast::PathSegment::cast);
    let segments = segments.map(|it| it.syntax().text().to_string().replace("::", ""));
    segments.collect()
}

/// The path in front of the name at `at` in `text`, which is the source of `module`: `crate::a` of
/// `crate::a::take`, and of `take` in `use crate::a::{stay, take};`, with the module that it stands
/// in. `None` when it has none.
pub(super) fn path_before(
    text: &str,
    at: usize,
    module: &[String],
    edition: Edition,
) -> Option<(Path, Vec<String>)> {
    let file = SourceFile::parse(text, edition).tree();
    let at = u32::try_from(at).ok()?;
    let token = file.syntax().token_at_offset(at.into()).right_biased()?;
    let path = token.parent_ancestors().find_map(ast::PathSegment::cast)?;
    let path = path.parent_path();
    let mut parts = path.qualifier().map_or_else(Vec::new, |it| parts_of(&it));
    let mut is_global = path.syntax().text().to_string().starts_with("::");
    // The first one of the trees has this path itself.
    let trees = path.syntax().ancestors().filter_map(ast::UseTree::cast);
    for path in trees.skip(1).filter_map(|it| it.path()) {
        parts = [parts_of(&path), parts].concat();
        is_global = path.syntax().text().to_string().starts_with("::");
    }
    if parts.is_empty() {
        return None;
    }
    let modules = path.syntax().ancestors().filter_map(ast::Module::cast);
    let names = modules.filter_map(|it| Some(it.name()?.text().to_string()));
    let mut within: Vec<String> = names.collect();
    within.extend(module.iter().rev().cloned());
    within.reverse();
    let path = Path::new(&parts, is_global, &within, edition);
    Some((path, within))
}

/// The modules in `text`, which is the source of `module`, that one first.
pub(super) fn scopes(text: &str, module: &[String], edition: Edition) -> Vec<Scope> {
    let file = SourceFile::parse(text, edition).tree();
    let mut found = Vec::new();
    collect(file.syntax(), module.to_vec(), edition, &mut found);
    found
}

fn collect(node: &SyntaxNode, module: Vec<String>, edition: Edition, found: &mut Vec<Scope>) {
    let at = found.len();
    found.push(Scope {
        module: module.clone(),
        uses: Vec::new(),
        items: Vec::new(),
    });
    for item in node.children().filter_map(ast::Item::cast) {
        if let ast::Item::Use(import) = &item {
            found[at].uses.extend(uses(import, &module, edition));
            continue;
        }
        let name = item.syntax().children().find_map(ast::Name::cast);
        let Some(name) = name.map(|it| it.text().to_string()) else {
            continue;
        };
        found[at].items.push(Named {
            name: name.clone(),
            kinds: kinds(&item),
            attributes: attributes(&item),
        });
        if let ast::Item::Module(it) = &item
            && let Some(items) = it.item_list()
        {
            let inner = [module.as_slice(), &[name]].concat();
            collect(items.syntax(), inner, edition, found);
        }
    }
}

fn uses(import: &ast::Use, within: &[String], edition: Edition) -> Vec<Use> {
    let (Some(tree), Some(word)) = (import.use_tree(), import.use_token()) else {
        return Vec::new();
    };
    let mut leaves = Vec::new();
    collect_leaves(&tree, &[], &mut leaves);
    let is_alone = leaves.len() == 1;
    let is_global = tree.syntax().text().to_string().starts_with("::");
    let first = import.attrs().next().map(|it| range(it.syntax()).start);
    let visibility = import.visibility();
    let word = usize::from(word.text_range().start());
    let visibility_at = visibility.as_ref().map(|it| range(it.syntax()).start);
    let visibility_at = visibility_at.unwrap_or(word);
    let leaves = leaves.into_iter().map(|(parts, local)| Use {
        path: Path::new(&parts, is_global, within, edition),
        local,
        span: first.unwrap_or(visibility_at)..range(import.syntax()).end,
        visibility_at,
        word,
        attributes: attributes(import),
        visibility: visibility.as_ref().map(|it| it.syntax().text().to_string()),
        is_alone,
    });
    leaves.collect()
}

/// The paths that `tree` leads to, each with the name that it gets, or none for a star.
fn collect_leaves(
    tree: &ast::UseTree,
    above: &[String],
    leaves: &mut Vec<(Vec<String>, Option<String>)>,
) {
    let mut parts = above.to_vec();
    if let Some(path) = tree.path() {
        parts.extend(parts_of(&path));
    }
    if let Some(list) = tree.use_tree_list() {
        for tree in list.use_trees() {
            collect_leaves(&tree, &parts, leaves);
        }
        return;
    }
    if tree.star_token().is_some() {
        return leaves.push((parts, None));
    }
    // `use a::{self}` is a use of `a`.
    if parts.len() > 1 && parts.last().is_some_and(|it| it == "self") {
        parts.pop();
    }
    let other = tree.rename().map(|it| {
        let name = it.name().map(|it| it.text().to_string());
        name.unwrap_or("_".to_string())
    });
    let local = other.or_else(|| parts.last().cloned());
    if let Some(local) = local {
        leaves.push((parts, Some(local)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(text: &str, edition: Edition) -> Vec<String> {
        let within = ["m".to_string(), "n".to_string()];
        let mut told = Vec::new();
        for scope in scopes(text, &within, edition) {
            for it in &scope.uses {
                let path = [&it.path.own, &it.path.other].map(|it| it.as_deref().unwrap_or("-"));
                told.push(format!(
                    "{}: {} {} {} {}{}",
                    scope.module.join("::"),
                    it.visibility.as_deref().unwrap_or("-"),
                    path[0],
                    path[1],
                    it.local.as_deref().unwrap_or("*"),
                    it.attributes.join("")
                ));
            }
        }
        told
    }

    #[test]
    fn a_use_is_found_with_its_module() {
        let text = "pub use a::*;\nuse ::b::*;\npub use crate::{\n    c::{d::*, E as F},\n    *,\n};\n\
                    pub mod prelude {\n    // All of it.\n    #[doc(inline)]\n    \
                    pub use super::super::g::{self, *};\n    pub(crate) use self::h::i;\n}\n";
        assert_eq!(
            told(text, Edition::CURRENT),
            [
                "m::n: pub crate::m::n::a ::a *",
                "m::n: - - ::b *",
                "m::n: pub crate::c::d - *",
                "m::n: pub crate::c::E - F",
                "m::n: pub crate - *",
                "m::n::prelude: pub crate::m::g - g#[doc(inline)]",
                "m::n::prelude: pub crate::m::g - *#[doc(inline)]",
                "m::n::prelude: pub(crate) crate::m::n::prelude::h::i - i",
            ]
        );
        let text = "mod x {\n    pub use a::*;\n    use ::b::c;\n}\n";
        assert_eq!(
            told(text, Edition::Edition2015),
            [
                "m::n::x: pub crate::a ::a *",
                "m::n::x: - crate::b::c ::b::c c"
            ]
        );
    }

    #[test]
    fn a_name_has_a_path_in_front() {
        let text = "use crate::a::{b::one, two};\nuse super::three as x;\nmod m {\n    \
                    fn f() { ::shop::four(); five(); self::six::<u8>(); }\n}\n";
        let path = |name: &str| {
            let path = path_before(
                text,
                text.find(name).unwrap(),
                &["n".into()],
                Edition::CURRENT,
            );
            path.map(|(it, _)| it.own.or(it.other).unwrap())
        };
        for (name, before) in [
            ("one", Some("crate::a::b")),
            ("two", Some("crate::a")),
            ("three", Some("crate")),
            ("four", Some("::shop")),
            ("five", None),
            ("six", Some("crate::n::m")),
        ] {
            assert_eq!(path(name).as_deref(), before, "{name}");
        }
    }

    #[test]
    fn an_item_has_the_kinds_of_its_names() {
        let text = "mod take;\npub fn take() {}\nstruct A;\nstruct B { b: u8 }\n\
                    macro_rules! m { () => {} }\n";
        let found = scopes(text, &[], Edition::CURRENT);
        let items = found[0].items.iter();
        let found: Vec<_> = items.map(|it| (it.name.as_str(), it.kinds)).collect();
        assert_eq!(
            found,
            [
                ("take", TYPE),
                ("take", VALUE),
                ("A", TYPE | VALUE),
                ("B", TYPE),
                ("m", MACRO)
            ]
        );
        assert!(is_condition("#[cfg(unix)]") && !is_condition("#[cfg_attr(unix, a)]"));
    }
}
