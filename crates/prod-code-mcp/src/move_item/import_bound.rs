/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Whether a file already binds a name, so a move does not import it a second time.

use super::imports::{use_statements, use_tree_entries};
use super::types::ModulePath;

/// Whether a top-level `use` of `text` already brings `name` into scope, by any path.
pub(crate) fn imports_name(text: &str, name: &str) -> bool {
    use_statements(text).into_iter().any(|(s, e)| {
        use_tree_entries(&text[s..e])
            .iter()
            .any(|(_, leaf)| leaf == name)
    })
}

/// Whether `text` (a file of module `from`) has a `use super::…::name;` that already reaches
/// `name` in module `to`: such an import stays correct after the move and needs no change.
pub(crate) fn super_import_reaches(
    text: &str,
    name: &str,
    from: &ModulePath,
    to: &ModulePath,
) -> bool {
    if from.krate != to.krate {
        return false;
    }
    use_statements(text).into_iter().any(|(s, e)| {
        use_tree_entries(&text[s..e]).iter().any(|(path, leaf)| {
            if leaf != name || path.contains(" as ") {
                return false;
            }
            let mut parts = path.split("::").map(str::trim);
            let mut up = 0;
            let mut rest: Vec<&str> = Vec::new();
            for part in parts.by_ref() {
                if rest.is_empty() && part == "super" {
                    up += 1;
                } else if rest.is_empty() && part == "self" && up == 0 {
                } else {
                    rest.push(part);
                }
            }
            if up == 0 || up > from.segments.len() {
                return false;
            }
            let mut resolved: Vec<&str> = from.segments[..from.segments.len() - up]
                .iter()
                .map(String::as_str)
                .collect();
            if rest.pop() != Some(name) {
                return false;
            }
            resolved.extend(rest);
            resolved == to.segments.iter().map(String::as_str).collect::<Vec<_>>()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(segments: &[&str]) -> ModulePath {
        ModulePath {
            krate: "demo".into(),
            segments: segments.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn a_super_import_of_the_destination_is_recognised() {
        let text = "use super::Shape;\n\nfn f() {}\n";
        assert!(super_import_reaches(
            text,
            "Shape",
            &module(&["b", "c"]),
            &module(&["b"])
        ));
        assert!(!super_import_reaches(
            text,
            "Shape",
            &module(&["a", "c"]),
            &module(&["b"])
        ));
        assert!(imports_name(text, "Shape"));
        assert!(!imports_name(text, "Other"));
    }
}
