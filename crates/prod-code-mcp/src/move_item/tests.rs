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
    use super::super::imports::{add_import, carry_imports, drop_import, mentions};
    use super::super::item::{cut, span_at, with_doc_comment};
    use super::super::module::{crate_name, declare_module, parent_module_file};
    use super::super::types::ModulePath;
    use super::super::uses::{requalify, uses_of_its_own};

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
    fn an_item_carries_the_imports_it_spells_and_no_others() {
        let source = "use anyhow::{Context, Result};\nuse std::path::Path;\n\nfn f() {}\n";
        let item = "fn moved(p: &Path) -> Result<()> { Ok(()) }";
        let (target, notes) = carry_imports(source, item, "//! Target.\n");
        assert!(target.contains("use anyhow::Result;"), "{target}");
        assert!(target.contains("use std::path::Path;"), "{target}");
        assert!(
            !target.contains("Context"),
            "an import the item does not spell is not carried: {target}"
        );
        assert_eq!(notes.len(), 2);

        let (again, notes) = carry_imports(source, item, &target);
        assert_eq!(again, target);
        assert!(notes.is_empty());
    }

    #[test]
    fn a_name_inside_a_longer_identifier_is_not_a_mention() {
        assert!(mentions("fn f(p: &Path) {}", "Path"));
        assert!(!mentions("fn f(p: &PathBuf) {}", "Path"));
        assert!(!mentions("let my_path = 1;", "path"));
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

        let own = |text: &str, at: (u32, u32)| uses_of_its_own(text, &[at], "take", "crate::new");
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
        let its_own = "fn f() { crate::new::take(1) }\nmacro_rules! t {\n    () => { $crate::new::take(take) }\n}\n";
        let places = [(1, 20), (3, 24), (3, 29)];
        assert_eq!(
            uses_of_its_own(caller, &places, "take", "crate::new"),
            its_own
        );
    }

    #[test]
    fn an_import_by_the_self_of_its_braces_is_carried_and_counts_as_one() {
        let source = "use crate::k::Kind::{self, One};\nuse crate::m::Shape;\n";
        let item = "pub fn f(_: Kind, _: Shape) {}";
        let (text, notes) = carry_imports(source, item, "");
        assert_eq!(text, "use crate::k::Kind;\nuse crate::m::Shape;\n");
        assert_eq!(notes.len(), 2, "{notes:?}");
        let (text, _) = carry_imports(source, "pub fn f() { Kind::from(One) }", "");
        assert_eq!(text, "use crate::k::Kind::One;\nuse crate::k::Kind;\n");
        let target = "use super::k::Kind::{self, *};\nuse super::m::Shape::{self};\n";
        assert_eq!(
            carry_imports(source, item, target),
            (target.to_string(), vec![])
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
    fn an_inherent_method_moves_into_another_modules_impl_of_the_same_type() {
        use super::super::item::move_inherent_method;

        let source = "\
pub struct CompactOrderBook {
    pub count: usize,
}

impl CompactOrderBook {
    pub fn new() -> Self {
        Self { count: 0 }
    }

    /// Executes an order.
    fn execute_native_order_with_owner(&mut self, delta: usize) {
        self.count += delta;
    }
}
";
        let target = "\
use super::*;

impl CompactOrderBook {
    pub fn reset(&mut self) {
        self.count = 0;
    }
}
";
        let blocks = crate::extract_field::impl_blocks(source);
        let (_, impl_at, impl_open, impl_close) = blocks[0];
        let (src_new, dst_new, item, _) = move_inherent_method(
            source,
            target,
            Some(0),
            (impl_at, impl_open, impl_close),
            10,
            11,
            13,
        );
        assert!(
            !src_new.contains("execute_native_order_with_owner"),
            "{src_new}"
        );
        assert!(src_new.contains("pub fn new()"), "{src_new}");
        assert!(
            dst_new
                .contains("pub(crate) fn execute_native_order_with_owner(&mut self, delta: usize)"),
            "moved method should be inserted into target impl with crate visibility: {dst_new}"
        );
        assert!(item.contains("pub(crate) fn execute_native_order_with_owner"));
    }

    #[test]
    fn nested_multiline_use_groups_narrow_without_stray_braces_or_stripped_prefixes() {
        let source = "\
use crate::p2p::{
    risk_snapshot::{
        PerpPosition, PortfolioMarginState, RiskAccount, RiskSnapshot, RiskTier,
    },
    spot_snapshot::{SpotAccount, SpotBalance},
};
";
        let unrelated_item = "#[test]\nfn check_deficits() {\n    assert_eq!(1, 1);\n}";
        let (target_unrelated, notes_unrelated) =
            carry_imports(source, unrelated_item, "use super::*;\n");
        assert_eq!(target_unrelated, "use super::*;\n");
        assert!(
            notes_unrelated.is_empty(),
            "closing brace of nested use group must not match function braces: {notes_unrelated:?}"
        );

        let using_item = "fn snapshot(acc: RiskAccount, bal: SpotBalance) {}";
        let (target_used, notes_used) = carry_imports(source, using_item, "//! Target.\n");
        assert!(
            target_used.contains(
                "use crate::p2p::{risk_snapshot::RiskAccount, spot_snapshot::SpotBalance};"
            ),
            "narrowed nested use must preserve submodule prefixes and balanced braces: {target_used}"
        );
        assert_eq!(notes_used.len(), 1);
    }

    #[test]
    fn child_path_module_and_use_super_glob_are_detected() {
        use super::super::imports::has_use_super_glob;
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
        assert!(has_use_super_glob("use super::*;\n\n#[test]\nfn t() {}\n"));
        assert!(!has_use_super_glob("use crate::foo;\n"));
    }

    #[test]
    fn extract_inline_module_replaces_block_with_path_mod_and_unindents_body() {
        use super::super::module::extract_inline_module;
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
        let (source_new, target_new) = extract_inline_module(source, 5, 13, "tests", file, target)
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

    /// #1502: an import of a name the target module defines itself is not carried there; it
    /// would name the item twice (E0255).
    #[test]
    fn an_import_of_a_name_the_target_defines_is_not_carried() {
        let source = "use crate::codemod::boundaries::opens_turbofish;\n\nfn ends_receiver(s: &str) -> bool {\n    opens_turbofish(s)\n}\n";
        let item = "fn ends_receiver(s: &str) -> bool {\n    opens_turbofish(s)\n}\n";
        let target = "//! Boundaries.\n\npub(crate) fn opens_turbofish(s: &str) -> bool {\n    s.starts_with(\"::<\")\n}\n";
        let (out, notes) = carry_imports(source, item, target);
        assert_eq!(out, target, "{notes:?}");
        assert!(notes.is_empty(), "{notes:?}");
        // Into a module that does not define it, the import is still carried.
        let (out, notes) = carry_imports(source, item, "//! Empty.\n");
        assert!(
            out.contains("use crate::codemod::boundaries::opens_turbofish;"),
            "{out}"
        );
        assert_eq!(notes.len(), 1, "{notes:?}");
    }
}
