/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a build on a node has without any wish: the features that are on by default, and the system.

use super::Owner;
use crate::move_item::rust_syntax::Condition;
use std::collections::BTreeSet;
use std::path::Path;

/// The features of a package that a plain `cargo check` has on.
fn defaults(manifest: &Path) -> BTreeSet<String> {
    let text = std::fs::read_to_string(manifest).unwrap_or_default();
    let doc: toml::Value = toml::from_str(&text).unwrap_or(toml::Value::Boolean(false));
    let mut next = vec!["default".to_string()];
    let mut all = BTreeSet::new();
    while let Some(one) = next.pop() {
        let parts = doc.get("features").and_then(|it| it.get(&one));
        let parts = parts.and_then(|it| it.as_array()).into_iter().flatten();
        if all.insert(one) {
            next.extend(parts.filter_map(|it| Some(it.as_str()?.to_string())));
        }
    }
    all
}

/// The build that the compiler makes when nobody asks for anything.
pub(in crate::move_item) struct PlainBuild {
    features: BTreeSet<String>,
}

impl PlainBuild {
    /// That of the crate of `owner`.
    pub fn of(owner: &Owner) -> Self {
        Self {
            features: defaults(&owner.manifest),
        }
    }

    /// Whether it meets the condition. `None` when nobody here knows, or for a part of it alone:
    /// there is one build with the tests, and one without them.
    pub fn meets(&self, condition: &Condition) -> Option<bool> {
        condition.is_met(&|atom| {
            let atom = atom.replace(' ', "");
            if let Some(name) = atom.strip_prefix("feature=") {
                // Another crate of the workspace can ask for one that is not on by itself.
                let is_on = self.features.contains(name.trim_matches('"'));
                return is_on.then_some(true);
            }
            match atom.as_str() {
                "unix" | "debug_assertions" => Some(true),
                "windows" => Some(false),
                _ => None,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::defaults;

    #[test]
    fn the_features_of_a_plain_build_are_those_that_the_default_leads_to() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("Cargo.toml");
        let text = "[features]\ndefault = [\"std\", \"dep:log\"]\nstd = [\"alloc\", \"base/std\"]\nalloc = []\nfast = []\n";
        std::fs::write(&file, text).unwrap();
        let all = defaults(&file);
        assert!(["std", "alloc"].iter().all(|it| all.contains(*it)) && !all.contains("fast"));
        assert!(!defaults(&folder.path().join("none")).contains("std"));
    }
}
