/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Who uses a changed contract (Protobuf, OpenAPI, GraphQL, JSON Schema). A user is a file that
//! names the contract: a build script, a generator's configuration, the header of generated code,
//! a test that loads it. A client that does not name it is not found, which the plan says.

use super::tree::{Tree, dir_of, join, name_of};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Consumer {
    pub path: String,
    pub contract: String,
}

#[derive(Debug, Default)]
pub(super) struct Consumers {
    pub found: Vec<Consumer>,
    /// What the search could not settle.
    pub uncertain: Vec<String>,
}

/// The kind of contract `path` is, from its name or the start of its text.
pub(super) fn contract_kind(tree: &Tree, path: &str) -> Option<&'static str> {
    let name = name_of(path).to_ascii_lowercase();
    let (stem, extension) = name.rsplit_once('.')?;
    match extension {
        "proto" => return Some("Protobuf"),
        "graphql" | "graphqls" | "gql" => return Some("GraphQL"),
        "json" | "yaml" | "yml" => {}
        _ => return None,
    }
    if stem.contains("openapi") || stem.contains("swagger") {
        return Some("OpenAPI");
    }
    if stem.ends_with(".schema") || stem.ends_with("-schema") {
        return Some("JSON Schema");
    }
    let text = tree.text(path)?;
    let start: String = text.chars().take(4096).collect();
    let declares = |key: &str| {
        start.lines().any(|line| {
            let line = line.trim_start_matches([' ', '\t', '{', '"', '\'']);
            line.strip_prefix(key).is_some_and(|rest| {
                rest.trim_start_matches(['"', '\''])
                    .trim_start()
                    .starts_with(':')
            })
        })
    };
    if declares("openapi") || declares("swagger") {
        Some("OpenAPI")
    } else if start.contains("json-schema.org/") {
        Some("JSON Schema")
    } else {
        None
    }
}

/// The files that name one of `contracts`, and those that name a contract which imports one.
pub(super) fn consumers(tree: &Tree, contracts: &BTreeSet<String>) -> Consumers {
    let mut result = Consumers::default();
    if contracts.is_empty() {
        return result;
    }
    let mut mentions: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let names: BTreeSet<String> = tree
        .listed()
        .iter()
        .chain(contracts)
        .filter(|path| contracts.contains(*path) || is_contract_name(path))
        .map(|path| name_of(path).to_string())
        .collect();
    let complete = tree.read_each(may_name_a_contract, |file, text| {
        for name in &names {
            for token in tokens_ending_with(text, name) {
                mentions
                    .entry(name.clone())
                    .or_default()
                    .push((file.to_string(), token));
            }
        }
    });
    let mut waiting: Vec<String> = contracts.iter().cloned().collect();
    let mut seen = contracts.clone();
    while let Some(contract) = waiting.pop() {
        let name = name_of(&contract);
        let same_name = tree
            .listed()
            .iter()
            .filter(|path| name_of(path) == name && **path != contract)
            .count();
        let mut doubtful = BTreeSet::new();
        for (file, token) in mentions.get(name).into_iter().flatten() {
            if *file == contract {
                continue;
            }
            match names_contract(file, token, &contract, same_name > 0) {
                Some(true) => {}
                Some(false) => {
                    doubtful.insert(file.clone());
                    continue;
                }
                None => continue,
            }
            if is_contract_name(file) && seen.insert(file.clone()) {
                waiting.push(file.clone());
            }
            let consumer = Consumer {
                path: file.clone(),
                contract: contract.clone(),
            };
            if !result.found.contains(&consumer) {
                result.found.push(consumer);
            }
        }
        if !doubtful.is_empty() {
            let doubtful: Vec<_> = doubtful.into_iter().take(5).collect();
            result.uncertain.push(format!(
                "{} name(s) {name}, and the checkout has {} other file(s) of that name than {contract}",
                doubtful.join(", "),
                same_name
            ));
        }
        result.uncertain.push(format!(
            "users of {contract} are the files that name it; one that does not is not found, and generated code is not generated again"
        ));
    }
    if !complete {
        result.uncertain.push(
            "the checkout has more files than were searched for users of the contract".into(),
        );
    }
    result
}

/// Whether `token`, written in `file`, means `contract`: yes when it is its path from the file,
/// or the end of its path. A bare name that several files have may mean another one (`false`).
fn names_contract(file: &str, token: &str, contract: &str, others: bool) -> Option<bool> {
    let relative = token.trim_start_matches("./");
    let mut dir = dir_of(file);
    let mut rest = relative;
    while let Some(up) = rest.strip_prefix("../") {
        dir = dir_of(dir);
        rest = up;
    }
    if join(dir, rest) == contract {
        return Some(true);
    }
    let ends = contract == rest || contract.ends_with(&format!("/{rest}"));
    ends.then_some(!others || rest.contains('/'))
}

/// Every path in `text` whose last part is `name`.
fn tokens_ending_with(text: &str, name: &str) -> Vec<String> {
    let in_path = |c: char| c.is_alphanumeric() || "._-/@+".contains(c);
    text.match_indices(name)
        .filter_map(|(at, _)| {
            let after = text[at + name.len()..].chars().next();
            // A full stop may end a sentence; `api.proto.bak` is another file.
            let ends = after.is_none_or(|c| !in_path(c) || c == '.')
                && !text[at + name.len()..]
                    .strip_prefix('.')
                    .is_some_and(|rest| rest.starts_with(char::is_alphanumeric));
            let start = text[..at]
                .char_indices()
                .rev()
                .take_while(|(_, c)| in_path(*c))
                .last()
                .map_or(at, |(index, _)| index);
            let token = &text[start..at + name.len()];
            (ends && (start == at || text[..at].ends_with('/'))).then(|| token.to_string())
        })
        .collect()
}

fn is_contract_name(path: &str) -> bool {
    let name = name_of(path);
    [".proto", ".graphql", ".graphqls", ".gql", ".schema.json"]
        .iter()
        .any(|end| name.ends_with(end))
}

fn may_name_a_contract(path: &str) -> bool {
    const CONFIGURATION: [&str; 12] = [
        "json", "yaml", "yml", "toml", "cmake", "gradle", "kts", "bazel", "sh", "mk", "proto",
        "graphql",
    ];
    let name = name_of(path);
    super::owner::language_of(name).is_some()
        || matches!(
            name,
            "Makefile" | "makefile" | "CMakeLists.txt" | "meson.build" | "BUILD"
        )
        || name.rsplit_once('.').is_some_and(|(_, extension)| {
            CONFIGURATION.contains(&extension) && !name.contains("lock")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_in_a_file_means_the_contract_its_path_ends_with() {
        let names = |file, token| names_contract(file, token, "spec/api.proto", false);
        assert_eq!(names("core/build.rs", "../spec/api.proto"), Some(true));
        assert_eq!(names("core/build.rs", "api.proto"), Some(true));
        assert_eq!(names("core/build.rs", "other/api.proto"), None);
        let ambiguous = |token| names_contract("a/b.go", token, "spec/api.proto", true);
        assert_eq!(ambiguous("api.proto"), Some(false));
        assert_eq!(ambiguous("spec/api.proto"), Some(true));
    }

    #[test]
    fn only_a_whole_file_name_counts() {
        let text =
            "// source: spec/api.proto\nimport \"my-api.proto\"; see api.proto. api.proto.bak";
        assert_eq!(
            tokens_ending_with(text, "api.proto"),
            ["spec/api.proto", "api.proto"]
        );
    }
}
