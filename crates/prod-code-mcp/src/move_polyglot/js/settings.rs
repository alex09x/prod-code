/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What the settings of a project say about its modules, in `tsconfig.json`, `jsconfig.json` and the
//! `imports` of `package.json`.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::files::{folder, is_relative};
use super::packages::{sources_of, texts};
use crate::move_item::ownership::normalize;

/// `"@/*": ["./src/*"]` in the settings of a project: what is around the star on both sides.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Alias {
    name: (String, String),
    pub has_star: bool,
    /// The paths, whole ones from the root of the file system.
    paths: Vec<(String, String)>,
}

#[derive(Default)]
pub(super) struct Settings {
    pub aliases: Vec<Alias>,
    /// An import has to say the ending of a script.
    pub has_endings: bool,
    /// It can say `.ts`.
    pub has_own_endings: bool,
    /// The compiler writes the scripts that run.
    has_output: bool,
    /// The compiler writes the types into the code that a class with decorators has.
    pub has_metadata: bool,
    /// It reads the types in the comments of JavaScript.
    pub has_checks: bool,
    /// It leaves in the code each import that is not said to be of types.
    pub keeps_imports: bool,
}

/// The files with settings.
const NAMES: [&str; 3] = ["tsconfig.json", "jsconfig.json", "package.json"];

/// Whether `folder` has settings of its own.
pub(super) fn are_in(folder: &Path) -> bool {
    NAMES.iter().any(|it| folder.join(it).is_file())
}

impl Settings {
    /// Those for the files of the folder `within`, of the nearest files above it.
    pub fn of(within: &Path, root: &Path) -> Self {
        let folders = within.ancestors().take_while(|it| it.starts_with(root));
        let folders: Vec<&Path> = folders.collect();
        let nearest = |names: &[&str]| {
            let mut paths = folders
                .iter()
                .flat_map(|it| names.iter().map(move |name| it.join(name)));
            paths.find(|it| it.is_file())
        };
        let compiler = nearest(&["tsconfig.json", "jsconfig.json"]);
        let mut found = compiler.map_or_else(Self::default, |it| Self::in_file(&it, 0));
        if let Some(file) = nearest(&["package.json"]) {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            let package: Value = serde_json::from_str(&text).unwrap_or_default();
            found.aliases.splice(0..0, imports_in(&file, &package));
            // Node runs what the compiler writes.
            found.has_endings |= found.has_output && package["type"] == "module";
        }
        // SvelteKit writes this one into settings that git ignores.
        if let Some(file) = nearest(&["svelte.config.js", "svelte.config.ts"]) {
            let lib = |name: &str, path: &str| Alias::new(name, folder(&file), [path.to_string()]);
            found.aliases.push(lib("$lib/*", "src/lib/*"));
            found.aliases.push(lib("$lib", "src/lib"));
        }
        found
    }

    /// What `file` says, or the ones that it extends or refers to.
    fn in_file(file: &Path, depth: usize) -> Self {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let settings: Value = serde_json::from_str(&plain_json(&text)).unwrap_or_default();
        let options = &settings["compilerOptions"];
        let mut found = Self {
            aliases: aliases_in(file, options),
            has_endings: ["module", "moduleResolution"].iter().any(|it| {
                let kind = options[it].as_str().unwrap_or_default().to_lowercase();
                ["node16", "node18", "node20", "nodenext"].contains(&kind.as_str())
            }),
            has_own_endings: options["allowImportingTsExtensions"] == true,
            has_output: options["outDir"].is_string() && options["noEmit"] != true,
            has_metadata: options["emitDecoratorMetadata"] == true,
            has_checks: options["checkJs"] == true,
            keeps_imports: options["verbatimModuleSyntax"] == true,
        };
        if depth > 5 {
            return found;
        }
        let names = |value: &Value| match value {
            Value::String(it) => vec![it.clone()],
            Value::Array(more) => {
                let more = more.iter().map(|it| it["path"].as_str().or(it.as_str()));
                more.flatten().map(String::from).collect()
            }
            _ => Vec::new(),
        };
        let says_module = options["module"].is_string() || options["moduleResolution"].is_string();
        for name in names(&settings["extends"]) {
            let above = other(folder(file), &name).map(|it| Self::in_file(&it, depth + 1));
            let above = above.unwrap_or_default();
            // `paths` and `baseUrl` come from there one without the other.
            if !options["paths"].is_object() {
                let is_known = |it: &Alias| {
                    found
                        .aliases
                        .iter()
                        .any(|own| own.is_base() && it.is_base())
                };
                let more: Vec<Alias> = above
                    .aliases
                    .into_iter()
                    .filter(|it| !is_known(it))
                    .collect();
                found.aliases.splice(0..0, more);
            }
            found.has_output |= above.has_output && options["noEmit"] != true;
            found.has_endings |= above.has_endings && !says_module;
            let is_silent = options["allowImportingTsExtensions"].is_null();
            found.has_own_endings |= above.has_own_endings && is_silent;
            found.has_metadata |= above.has_metadata && options["emitDecoratorMetadata"].is_null();
            found.has_checks |= above.has_checks && options["checkJs"].is_null();
            let is_silent = options["verbatimModuleSyntax"].is_null();
            found.keeps_imports |= above.keeps_imports && is_silent;
        }
        // The settings of a project in parts say nothing themselves.
        for name in names(&settings["references"]) {
            let path = other(folder(file), &format!("./{name}"));
            let part = path.map(|it| Self::in_file(&it, depth + 1));
            let part = part.unwrap_or_default();
            if found.aliases.is_empty() {
                found.aliases = part.aliases;
            }
            found.has_endings |= part.has_endings && !says_module;
            found.has_own_endings |= part.has_own_endings;
            found.has_metadata |= part.has_metadata;
            found.has_checks |= part.has_checks;
            found.keeps_imports |= part.keeps_imports;
        }
        found
    }
}

/// The settings file that `name` in one of `folder` is.
fn other(folder: &Path, name: &str) -> Option<PathBuf> {
    let is_near = is_relative(name) || Path::new(name).is_absolute();
    let starts: Vec<PathBuf> = match is_near {
        true => vec![folder.to_path_buf()],
        false => {
            let folders = folder.ancestors();
            folders.map(|it| it.join("node_modules")).collect()
        }
    };
    let paths = starts.iter().flat_map(|start| {
        let path = normalize(&start.join(name));
        let longer = format!("{}.json", path.to_string_lossy());
        [path.clone(), longer.into(), path.join("tsconfig.json")]
    });
    paths.into_iter().find(|it| it.is_file())
}

fn aliases_in(file: &Path, options: &Value) -> Vec<Alias> {
    let base = options["baseUrl"].as_str().map(|it| folder(file).join(it));
    let mut found = Vec::new();
    if let Some(paths) = options["paths"].as_object() {
        let folder = base.as_deref().unwrap_or(folder(file));
        found.extend(paths.iter().map(|(name, paths)| {
            let paths = paths.as_array().into_iter().flatten();
            let paths = paths.filter_map(|it| it.as_str().map(String::from));
            Alias::new(name, folder, paths)
        }));
        // The longest name before the star wins.
        found.sort_by_key(|alias| std::cmp::Reverse(alias.name.0.len()));
    }
    if let Some(base) = &base {
        found.push(Alias::new("*", base, ["*".to_string()]));
    }
    found
}

/// `"imports": { "#utils": "./src/utils.js" }` of the `settings` in a `package.json`.
fn imports_in(file: &Path, settings: &Value) -> Vec<Alias> {
    let imports = settings["imports"].as_object().into_iter().flatten();
    let mut found: Vec<Alias> = imports
        .map(|(name, value)| {
            let mut paths = Vec::new();
            texts(value, "*", &mut paths);
            let paths = paths.iter().filter(|it| is_relative(it));
            let paths: Vec<String> = paths.flat_map(|it| sources_of(it)).collect();
            Alias::new(name, folder(file), paths)
        })
        .collect();
    found.sort_by_key(|alias| std::cmp::Reverse(alias.name.0.len()));
    found
}

impl Alias {
    fn new(name: &str, folder: &Path, paths: impl IntoIterator<Item = String>) -> Self {
        let halves = |text: &str| match text.split_once('*') {
            Some((before, after)) => (before.to_string(), after.to_string()),
            None => (text.to_string(), String::new()),
        };
        // The star is no part of a path that could be made shorter.
        let whole = |path: String| halves(&normalize(&folder.join(path)).to_string_lossy());
        Self {
            name: halves(name),
            has_star: name.contains('*'),
            paths: paths.into_iter().map(whole).collect(),
        }
    }

    /// Whether it stands for a single file, or as `@shop/*` for `./packages/*/src` for one of each
    /// package.
    pub fn is_for_one(&self) -> bool {
        !self.has_star || self.paths.iter().any(|(_, end)| end.contains('/'))
    }

    /// Whether it is that of `baseUrl`, by which each file has a name like that of a package.
    pub fn is_base(&self) -> bool {
        self.has_star && self.name.0.is_empty() && self.name.1.is_empty()
    }

    pub fn paths_of(&self, module: &str) -> impl Iterator<Item = String> {
        let (before, after) = &self.name;
        let rest = module.strip_prefix(before.as_str());
        let rest = rest.and_then(|rest| rest.strip_suffix(after.as_str()));
        let rest = rest.filter(|rest| self.has_star || rest.is_empty());
        let paths = rest.map(|rest| {
            let path = |(before, after): &(String, String)| format!("{before}{rest}{after}");
            self.paths.iter().map(path).collect::<Vec<_>>()
        });
        paths.unwrap_or_default().into_iter()
    }

    /// Its name for `path`, a whole one.
    pub fn name_of(&self, path: &str) -> Option<String> {
        let (before, after) = &self.name;
        self.paths.iter().find_map(|(start, end)| {
            let rest = path.strip_prefix(start.as_str())?;
            let rest = rest.strip_suffix(end.as_str())?;
            let is_it = self.has_star || rest.is_empty();
            is_it.then(|| format!("{before}{rest}{after}"))
        })
    }
}

/// `text` without comments and without commas at the end of a list, as such files may have.
pub(super) fn plain_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.char_indices().peekable();
    while let Some((at, c)) = rest.next() {
        let ahead = &text[at..];
        if c == '"' {
            out.push(c);
            while let Some((_, c)) = rest.next() {
                out.push(c);
                match c {
                    '\\' => out.extend(rest.next().map(|(_, c)| c)),
                    '"' => break,
                    _ => {}
                }
            }
        } else if ahead.starts_with("//") || ahead.starts_with("/*") {
            let is_line = ahead.starts_with("//");
            let end = if is_line {
                ahead.find('\n')
            } else {
                ahead.find("*/").map(|it| it + 2)
            };
            let end = at + end.unwrap_or(ahead.len());
            while rest.next_if(|(at, _)| *at < end).is_some() {}
        } else {
            if matches!(c, '}' | ']') {
                let kept = out.trim_end().trim_end_matches(',').len();
                out.truncate(kept);
            }
            out.push(c);
        }
    }
    out
}
