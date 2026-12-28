/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The places in a Rust source that lead to another file by its path: `mod x;`, `#[path]` and the
//! `include` macros.

use crate::move_item::ownership::normalize;
use crate::move_item::rust_syntax::declarations;
use ra_ap_syntax::{AstNode, AstToken, Edition, SourceFile, SyntaxToken, T, ast};
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

const INCLUDES: [&str; 3] = ["include", "include_str", "include_bytes"];

/// A place in a source that leads to a file by its path.
pub(super) struct Lead {
    pub at: usize,
    /// How the place says it.
    pub what: String,
    /// The paths that it can mean, from the folder of the source. The first with a file is it.
    pub paths: Vec<PathBuf>,
    /// The paths are from the folder of the package instead, by `env!("CARGO_MANIFEST_DIR")`.
    pub is_from_package: bool,
    /// Where the path stands in an `include` macro.
    pub argument: Option<Range<usize>>,
}

/// The folder of the package that `file` is in, also when that one is not there yet.
pub(super) fn package_of(file: &Path) -> Option<&Path> {
    let mut folders = file.ancestors().skip(1);
    folders.find(|folder| folder.join("Cargo.toml").is_file())
}

/// `file` from `folder`, which has to be there, with slashes.
pub(super) fn from_folder(folder: &Path, file: &Path) -> String {
    let (mut up, mut around) = (String::new(), folder);
    while !file.starts_with(around) {
        up.push_str("../");
        around = around.parent().unwrap_or(Path::new(""));
    }
    let below = file.strip_prefix(around).unwrap_or(file);
    let below: Vec<_> = below.iter().map(|part| part.to_string_lossy()).collect();
    format!("{up}{}", below.join("/"))
}

/// Every place in `text`, the source of a file called `stem`, that leads to another file.
pub(super) fn leads(text: &str, stem: &str) -> Vec<Lead> {
    let mut leads = Vec::new();
    modules(text, 0..text.len(), &mut Vec::new(), stem, &mut leads);
    includes(text, &mut leads);
    leads
}

/// The modules in `scope` that have a file of their own. `within` are the inline ones around it.
fn modules(
    text: &str,
    scope: Range<usize>,
    within: &mut Vec<String>,
    stem: &str,
    leads: &mut Vec<Lead>,
) {
    for module in declarations(text, scope, Edition::CURRENT) {
        let name = module
            .name
            .strip_prefix("r#")
            .unwrap_or(&module.name)
            .to_string();
        if let Some(scope) = module.inline {
            within.push(name);
            modules(text, scope, within, stem, leads);
            within.pop();
            continue;
        }
        // From the folder of a `mod.rs`, or from that of the module beside its file.
        let inner: PathBuf = within.iter().collect();
        let folders = [inner.clone(), Path::new(stem).join(&inner)];
        let what = text[module.span.clone()].trim().to_string();
        let mut lead = |what: String, paths| {
            leads.push(Lead {
                at: module.name_at,
                what,
                paths,
                is_from_package: false,
                argument: None,
            });
        };
        for path in module.path.iter().chain(&module.cfg_paths) {
            let paths = match within.is_empty() {
                true => vec![PathBuf::from(path)],
                false => folders.iter().map(|folder| folder.join(path)).collect(),
            };
            lead(format!("#[path = \"{path}\"] mod {name};"), paths);
        }
        if module.path.is_none() {
            let own = |folder: &PathBuf| {
                [
                    folder.join(format!("{name}.rs")),
                    folder.join(&name).join("mod.rs"),
                ]
            };
            let what = what.lines().last().unwrap_or_default().trim().to_string();
            lead(what, folders.iter().flat_map(own).collect());
        }
    }
}

fn string_of(token: &SyntaxToken) -> Option<String> {
    let literal = ast::String::cast(token.clone())?;
    literal.value().ok().map(|text| text.into_owned())
}

/// The path in `concat!(env!("CARGO_MANIFEST_DIR"), "/help.txt")`, and how many of the tokens it is.
fn path_from_package(tokens: &[SyntaxToken]) -> Option<(String, usize)> {
    const PACKAGE: [&str; 8] = [
        "concat",
        "!",
        "(",
        "env",
        "!",
        "(",
        "\"CARGO_MANIFEST_DIR\"",
        ")",
    ];
    let texts = tokens.iter().map(|token| token.text()).take(PACKAGE.len());
    if !texts.eq(PACKAGE) {
        return None;
    }
    let (mut path, mut at) = (String::new(), PACKAGE.len());
    while tokens.get(at)?.text() == "," {
        at += 1;
        // A comma can stand at the end.
        if let Some(part) = string_of(tokens.get(at)?) {
            path.push_str(&part);
            at += 1;
        }
    }
    let is_whole = tokens.get(at)?.text() == ")" && path.starts_with('/');
    is_whole.then(|| (path.trim_start_matches('/').to_string(), at + 1))
}

/// `include_str!("help.txt")`, also in the arguments of another macro.
pub(super) fn includes(text: &str, leads: &mut Vec<Lead>) {
    let file = SourceFile::parse(text, Edition::CURRENT).tree();
    let tokens = file
        .syntax()
        .descendants_with_tokens()
        .filter_map(|part| part.into_token());
    let tokens: Vec<_> = tokens.filter(|token| !token.kind().is_trivia()).collect();
    for (at, part) in tokens.windows(4).enumerate() {
        let is_call = INCLUDES.contains(&part[0].text())
            && part[1].kind() == T![!]
            && matches!(part[2].kind(), T!['('] | T!['['] | T!['{']);
        if !is_call {
            continue;
        }
        let behind = &tokens[at + 3..];
        let plain = string_of(&part[3]).map(|path| (path, 1));
        let is_from_package = plain.is_none();
        let Some((path, count)) = plain.or_else(|| path_from_package(behind)) else {
            continue;
        };
        let argument = Range {
            start: behind[0].text_range().start().into(),
            end: usize::from(behind[count - 1].text_range().end()),
        };
        leads.push(Lead {
            at: part[0].text_range().start().into(),
            what: format!("{}!({})", part[0].text(), &text[argument.clone()]),
            paths: vec![PathBuf::from(path)],
            is_from_package,
            argument: Some(argument),
        });
    }
}

/// The `text` of the file `old`, which becomes `new`, with the paths in its `include` macros leading to
/// the same files. Those of them that move are in `to`, each with its new place. `None` when nothing in
/// it changes.
pub(crate) fn relinked(
    text: &str,
    (old, new): (&Path, &Path),
    to: &HashMap<PathBuf, PathBuf>,
) -> Option<String> {
    let mut found = Vec::new();
    if text.contains("include") {
        includes(text, &mut found);
    }
    let mut out = text.to_string();
    for lead in found.into_iter().rev() {
        let base = |file: &Path| {
            let folder = match lead.is_from_package {
                true => package_of(file),
                false => file.parent(),
            };
            folder.map(Path::to_path_buf)
        };
        let (Some(argument), Some(was), Some(is)) = (lead.argument, base(old), base(new)) else {
            continue;
        };
        let file = normalize(&was.join(&lead.paths[0]));
        let file = Some(file).filter(|it| it.is_file());
        let Some(file) = file.map(|it| to.get(&it).cloned().unwrap_or(it)) else {
            continue;
        };
        if normalize(&is.join(&lead.paths[0])) == file {
            continue;
        }
        let path = from_folder(&is, &file);
        let by = match lead.is_from_package {
            true => format!(
                "concat!(env!(\"CARGO_MANIFEST_DIR\"), {:?})",
                format!("/{path}")
            ),
            false => format!("{path:?}"),
        };
        out.replace_range(argument, &by);
    }
    (out != text).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::relinked;
    use std::collections::HashMap;

    #[test]
    fn a_path_in_an_include_macro_leads_to_the_same_file() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        for file in [
            "Cargo.toml",
            "data/far.txt",
            "src/a/b/own.txt",
            "src/a/near.txt",
        ] {
            let file = root.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "").unwrap();
        }
        let to = [("src/a/b/own.txt", "src/c/d/b/own.txt")];
        let to = to.map(|(old, new)| (root.join(old), root.join(new)));
        let to = HashMap::from(to);
        let of = |text: &str, old: &str, new: &str| {
            relinked(text, (&root.join(old), &root.join(new)), &to)
        };
        let text = "#![doc = include_str!(\"near.txt\")]\nconst A: &str = include_str!(\"../../data/far.txt\");\n\
                    const B: &str = include_str!(\"b/own.txt\");\nconst C: &str = include_str!(\"none.txt\");\n\
                    const D: &str = include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/src/a/b/own.txt\"));\n";
        let wanted = "#![doc = include_str!(\"../../a/near.txt\")]\nconst A: &str = include_str!(\"../../../data/far.txt\");\n\
                      const B: &str = include_str!(\"b/own.txt\");\nconst C: &str = include_str!(\"none.txt\");\n\
                      const D: &str = include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/src/c/d/b/own.txt\"));\n";
        let moved = of(text, "src/a/b.rs", "src/c/d/b.rs");
        assert_eq!(moved.as_deref(), Some(wanted));
        let build = "fn main() { include_str!(\"src/a/b/own.txt\"); }";
        let wanted = "fn main() { include_str!(\"src/c/d/b/own.txt\"); }";
        assert_eq!(of(build, "build.rs", "build.rs").as_deref(), Some(wanted));
        assert_eq!(
            of("include_str!(\"near.txt\")", "src/a/b.rs", "src/a/c.rs"),
            None
        );
    }
}
