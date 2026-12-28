/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

#[cfg(test)]
mod tests {
    use super::super::imports::{add_import, drop_import};
    use super::super::item::{cut, span_at, with_doc_comment};
    use super::super::module::{crate_name, declare_module, parent_module_file};
    use super::super::own_uses::{Alone, uses_of_its_own};
    use super::super::types::ModulePath;
    use super::super::uses::requalify;

    #[test]
    fn a_new_module_is_declared_after_the_last_mod_or_at_the_top() {
        let with_mods = "//! Root.\n\npub mod a;\nmod b;\n\npub fn f() {}\n";
        assert_eq!(
            declare_module(with_mods, "util", true),
            "//! Root.\n\npub mod a;\nmod b;\npub mod util;\n\npub fn f() {}\n"
        );
        let without = "//! Root.\n#![allow(dead_code)]\npub fn f() {}\n";
        assert_eq!(
            declare_module(without, "util", false),
            "//! Root.\n#![allow(dead_code)]\nmod util;\n\npub fn f() {}\n"
        );
        let with_tests = "mod a;\n\npub fn f() {}\n\n#[cfg(test)]\nmod tests;\n";
        assert_eq!(
            declare_module(with_tests, "util", false),
            "mod a;\nmod util;\n\npub fn f() {}\n\n#[cfg(test)]\nmod tests;\n"
        );
        let nested = "fn f() {\n    mod inner;\n}\n";
        assert!(declare_module(nested, "util", false).starts_with("mod util;\n\nfn f()"));
        assert_eq!(
            declare_module("\nuse crate::x;\n", "util", true),
            "pub mod util;\n\nuse crate::x;\n"
        );
    }

    #[test]
    fn a_new_module_s_parent_is_the_crate_root_or_the_directory_s_module() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("src");
        std::fs::create_dir_all(src.join("a")).unwrap();
        std::fs::write(src.join("lib.rs"), "").unwrap();
        std::fs::write(src.join("a.rs"), "").unwrap();
        assert_eq!(
            parent_module_file(&src.join("util.rs")),
            Some(src.join("lib.rs"))
        );
        assert_eq!(
            parent_module_file(&src.join("a/util.rs")),
            Some(src.join("a.rs"))
        );
        assert_eq!(parent_module_file(&src.join("b/util.rs")), None);
    }

    #[test]
    fn a_crate_name_comes_from_lib_then_package_and_is_spelled_in_rust() {
        assert_eq!(
            crate_name("[package]\nname = \"prod-code-mcp\"\n").as_deref(),
            Some("prod_code_mcp")
        );
        assert_eq!(
            crate_name("[package]\nname = \"a\"\n\n[lib]\nname = \"b\"\n").as_deref(),
            Some("b")
        );
        assert_eq!(crate_name("[dependencies]\nname = \"x\"\n"), None);
    }

    #[test]
    fn a_module_spells_itself_one_way_inside_its_crate_and_another_outside() {
        let m = ModulePath {
            krate: "prod_code_mcp".into(),
            segments: vec!["fixture".into()],
        };
        assert_eq!(m.spelled_from("prod_code_mcp"), "crate::fixture");
        assert_eq!(m.spelled_from("prod_code_client"), "prod_code_mcp::fixture");
        assert_eq!(m.absolute(), "prod_code_mcp::fixture");
    }

    #[test]
    fn a_doc_comment_and_its_attributes_are_part_of_the_item() {
        let text = "use a;\n\n/// What it does.\n#[inline]\npub fn f() {}\n";
        assert_eq!(with_doc_comment(text, 5), 3);
        let (rest, item) = cut(text, 3, 5);
        assert_eq!(item, "/// What it does.\n#[inline]\npub fn f() {}");
        assert_eq!(rest, "use a;\n\n");
    }

    #[test]
    fn an_import_is_dropped_whole_or_narrowed_to_what_is_left() {
        let (text, notes) = drop_import("use a::b::Name;\nuse c::D;\n", "Name");
        assert_eq!(text, "use c::D;\n");
        assert_eq!(notes.len(), 1);

        let (text, notes) = drop_import("use a::{B, Name, C};\n", "Name");
        assert_eq!(text, "use a::{B, C};\n");
        assert!(notes[0].contains("narrowed"));

        let (text, notes) = drop_import("use a::b::Other;\n", "Name");
        assert_eq!(text, "use a::b::Other;\n");
        assert!(notes.is_empty());

        // A glob and an anonymous trait import name nothing, and stay: counted by named leaves
        // alone, the whole statement went.
        let (text, _) = drop_import("use m::{Name, *, Trait as _};\n", "Name");
        assert_eq!(text, "use m::{*, Trait as _};\n");
        let (text, _) = drop_import("use m::{Name, Other, *};\n", "Name");
        assert_eq!(text, "use m::{Other, *};\n");
        // In a nested group too: only the outer list was looked at.
        let (text, _) = drop_import("use m::{Name, sub::{*, Trait as _}};\n", "Name");
        assert_eq!(text, "use m::{sub::*, sub::Trait as _};\n");
        // A line comment after a glob does not hide it.
        let (text, _) = drop_import("pub use m::{Name, sub::{* // keep\n}};\n", "Name");
        assert_eq!(text, "pub use m::{sub::*};\n");
        // A block comment is beyond the scan: the statement stays, with a note.
        let source = "use m::{Name, sub::{* /* keep */}};\n";
        let (text, notes) = drop_import(source, "Name");
        assert_eq!(text, source);
        assert!(notes[0].contains("could be read"), "{notes:?}");
        // Spaced tokens are the same glob.
        let (text, _) = drop_import("pub use m::{Name, sub:: *};\n", "Name");
        assert_eq!(text, "pub use m::{sub::*};\n");
        // A leaf neither scan reads leaves the statement alone.
        let source = "use m::{Name, sub::{*, 'x}};\n";
        let (text, notes) = drop_import(source, "Name");
        assert_eq!(text, source);
        assert!(notes[0].contains("could be read"), "{notes:?}");
    }

    #[test]
    fn an_import_lands_after_the_ones_that_are_there_and_never_twice() {
        let text = "//! A module.\n\nuse a::B;\nuse c::D;\n\npub fn f() {}\n";
        let once = add_import(text, "use e::F;");
        assert_eq!(
            once,
            "//! A module.\n\nuse a::B;\nuse c::D;\nuse e::F;\n\npub fn f() {}\n"
        );
        assert_eq!(add_import(&once, "use e::F;"), once);
    }

    #[test]
    fn an_import_goes_under_the_header_when_the_file_has_none() {
        let text = "//! A module.\n\npub fn f() {}\n";
        assert_eq!(
            add_import(text, "use e::F;"),
            "//! A module.\n\nuse e::F;\npub fn f() {}\n"
        );
    }

    #[test]
    fn an_import_inside_a_body_is_not_one_of_the_files_imports() {
        let text = "use a::B;\n\nfn f() {\n    use std::io::Write;\n}\n";
        assert_eq!(
            add_import(text, "use e::F;"),
            "use a::B;\nuse e::F;\n\nfn f() {\n    use std::io::Write;\n}\n"
        );
        let (out, notes) = drop_import(text, "Write");
        assert_eq!(out, text);
        assert!(notes.is_empty());
    }

    #[test]
    fn a_qualified_reference_is_requalified_and_a_bare_one_is_left_to_its_import() {
        let text = "fn g() {\n    crate::old::Name::new();\n    Name::new();\n}\n";
        let changed = requalify(text, (&[(2, 17), (3, 5)], &[]), "Name", "crate::new_home");
        assert_eq!(
            changed.text,
            "fn g() {\n    crate::new_home::Name::new();\n    Name::new();\n}\n"
        );
        assert_eq!(
            changed.bare, 1,
            "the bare `Name` is the import's job, not this one's"
        );
    }

    /// The import kept its old path in the braces, beside a new one that nobody asked for.
    #[test]
    fn an_import_that_gives_another_name_goes_on_from_the_new_module() {
        let moved =
            |text: &str, at: (u32, u32)| requalify(text, (&[at], &[]), "take", "crate::new").text;
        assert_eq!(
            moved(
                "use super::a::{b, take as pull, c};\nfn f() { pull() }\n",
                (1, 19)
            ),
            "use super::a::{b, c};\nuse crate::new::take as pull;\nfn f() { pull() }\n"
        );
        assert_eq!(
            moved("use a::take as pull;\n", (1, 8)),
            "use crate::new::take as pull;\n"
        );
        // Not an import.
        assert_eq!(
            moved("fn f() { a::take as fn() }\n", (1, 13)),
            "fn f() { crate::new::take as fn() }\n"
        );

        let own = |text: &str, at: (u32, u32)| {
            uses_of_its_own(text, &[at], ("take", Alone::InCode), "crate::new")
        };
        assert_eq!(
            own("use a::{b, take as pull};\nfn f() { pull() }\n", (1, 12)),
            "use a::{b};\nuse crate::new::take as pull;\nfn f() { pull() }\n"
        );
        let lines = "use a::{\n    b,\n    take as pull,\n};\n";
        assert_eq!(
            moved(lines, (3, 5)),
            "use a::{\n    b,\n};\nuse crate::new::take as pull;\n"
        );
        let lines = "use a::{\n    take as pull,\n    b,\n};\n";
        assert_eq!(
            moved(lines, (2, 5)),
            "use a::{\n    b,\n};\nuse crate::new::take as pull;\n"
        );
        assert_eq!(
            own("mod t {\n    use crate::a::take as pull;\n}\n", (2, 19)),
            "mod t {\n    use crate::new::take as pull;\n}\n"
        );
        let plain = "use a::take;\n";
        assert_eq!(own(plain, (1, 8)), plain, "that one is dropped");
        // A caller that had it by its path kept that, and the item is no more there.
        let caller = "fn f() { crate::a::take(1) }\nmacro_rules! t {\n    () => { $crate::a::take(take) }\n}\n";
        let its_own =
            "fn f() { take(1) }\nmacro_rules! t {\n    () => { $crate::new::take(take) }\n}\n";
        let places = [(1, 20), (3, 24), (3, 29)];
        assert_eq!(
            uses_of_its_own(caller, &places, ("take", Alone::InCode), "crate::new"),
            its_own
        );
    }

    #[test]
    fn the_smallest_declaration_containing_a_line_is_the_one_that_moves() {
        let symbols = serde_json::json!([
            { "name": "Outer", "range": { "start": { "line": 0 }, "end": { "line": 20 } },
              "children": [
                { "name": "inner", "range": { "start": { "line": 4 }, "end": { "line": 8 } } }
              ] }
        ]);
        assert_eq!(span_at(&symbols, 6), Some(("inner".to_string(), 5, 9)));
        assert_eq!(span_at(&symbols, 2), Some(("Outer".to_string(), 1, 21)));
    }

    #[test]
    fn function_parameter_and_local_children_do_not_shadow_enclosing_function_span() {
        let symbols = serde_json::json!([
            {
                "name": "_immutable_remote_base",
                "kind": 12,
                "range": { "start": { "line": 72 }, "end": { "line": 83 } },
                "children": [
                    {
                        "name": "base_url",
                        "kind": 13,
                        "range": { "start": { "line": 72 }, "end": { "line": 72 } }
                    },
                    {
                        "name": "parsed",
                        "kind": 13,
                        "range": { "start": { "line": 74 }, "end": { "line": 74 } }
                    }
                ]
            }
        ]);
        assert_eq!(
            span_at(&symbols, 73),
            Some(("_immutable_remote_base".to_string(), 73, 84))
        );
        assert_eq!(
            span_at(&symbols, 75),
            Some(("_immutable_remote_base".to_string(), 73, 84))
        );
    }

    #[test]
    fn a_place_that_is_no_item_is_told() {
        use super::super::ensure_named;

        let source = "macro_rules! imp {\n    () => {\n        fn count() {}\n    };\n}\nimp!();\nfn r#type() {}\n\
                      a::flags! {\n    struct Options: u8;\n}\n";
        let ws = prod_code_testkit::Workspace::new(&[("src/a.rs", source)]);
        let (root, file) = (ws.root(), ws.path("src/a.rs"));
        let told = |place: (u32, u32), symbol: &str| {
            let named = ensure_named(&root, &file, place, symbol);
            named.map_err(|error| error.to_string())
        };
        assert_eq!(told((1, 14), "imp"), Ok(()));
        assert_eq!(told((7, 4), "a::type"), Ok(()));
        let error = told((3, 12), "Shelf::count").unwrap_err();
        assert!(
            error.contains("`count` at src/a.rs:3 stands inside of `imp`"),
            "{error}"
        );
        let error = told((9, 12), "Options").unwrap_err();
        assert!(
            error.contains("`Options` at src/a.rs:9 is made by `a::flags! { .. }`"),
            "{error}"
        );
        for place in [(2, 5), (7, 4)] {
            let error = told(place, "count").unwrap_err();
            assert!(error.contains("The index"), "{error}");
        }
    }

    #[test]
    fn child_path_module_is_detected() {
        use super::super::ownership::Graph;

        let source = "\
pub fn compute() -> u32 { 42 }

#[cfg(test)]
#[path = \"abstraction_deficit_tests.rs\"]
mod deficits;
";
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname='fixture'\nversion='0.1.0'\n",
        )
        .unwrap();
        let lib = root.join("src/lib.rs");
        std::fs::write(&lib, source).unwrap();
        let graph = Graph::load(&root, &lib).unwrap();
        let owners = graph
            .owners(&root.join("src/abstraction_deficit_tests.rs"), None)
            .unwrap();
        assert_eq!(owners[0].module.segments, ["deficits"]);
        assert_eq!(graph.parent(&owners[0]).unwrap().file, lib);
        assert!(
            graph
                .owners(&root.join("src/other_tests.rs"), None)
                .is_err()
        );
    }

    #[test]
    fn extract_inline_module_replaces_block_with_path_mod_and_unindents_body() {
        use super::super::inline::split;
        use std::path::Path;

        let source = "\
pub fn ema() -> u64 {
    7
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ema_returns_seven() {
        assert_eq!(ema(), 7);
    }
}
";
        let file = Path::new("/repo/src/oracle_ema.rs");
        let target = Path::new("/repo/src/oracle_ema_tests.rs");
        let edition = ra_ap_syntax::Edition::CURRENT;
        let (source_new, target_new) = split(source, (6, "tests"), (file, target), edition)
            .expect("inline module should be extracted");
        assert_eq!(
            source_new,
            "pub fn ema() -> u64 {\n    7\n}\n\n#[cfg(test)]\n#[path = \"oracle_ema_tests.rs\"]\nmod tests;\n"
        );
        assert_eq!(
            target_new,
            "use super::*;\n\n#[test]\nfn ema_returns_seven() {\n    assert_eq!(ema(), 7);\n}\n"
        );
    }
}
