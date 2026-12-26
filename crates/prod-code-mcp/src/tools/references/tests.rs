/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::across::{
    ImportMatch, imports_declaration, is_occurrence_shadowed, mask_executable_code,
    masked_code_string,
};
use std::path::Path;

mod handler_coverage;

#[test]
fn imports_declaration_resolves_relative_paths_and_filters_strings_urls_and_shadowing() {
    let caller = Path::new("/ws/src/pages/index.astro");
    let decl_ts = Path::new("/ws/src/data/caseStudies.ts");
    let decl_idx = Path::new("/ws/src/data/caseStudies/index.ts");
    let astro_text = "---\nimport {\n  type CaseStudy,\n  caseStudies,\n} from '../data/caseStudies';\nconst label = \"caseStudies\";\nconst r = total! / caseStudies.length / 2 + π / caseStudies.length / 2;\nfunction render(caseStudies: string) {\n  return caseStudies;\n}\n---\n<a href=\"https://example.org\">{/[}]/.test(caseStudies[0]) ? `Value: ${caseStudies.length / 2}` : /caseStudies/.source}</a>\n";
    assert_eq!(
        imports_declaration(astro_text, caller, decl_ts, "caseStudies"),
        ImportMatch::Proven
    );
    assert_eq!(
        imports_declaration(astro_text, caller, decl_idx, "CaseStudy"),
        ImportMatch::Proven
    );
    let page_b = Path::new("/ws/src/b/Page.astro");
    let rel_imp = "import { foo } from './data.js';\n";
    assert_eq!(
        imports_declaration(rel_imp, page_b, Path::new("/ws/src/a/data.js"), "foo"),
        ImportMatch::None
    );
    assert_eq!(
        imports_declaration(rel_imp, page_b, Path::new("/ws/src/b/data.js"), "foo"),
        ImportMatch::Proven
    );
    assert_eq!(
        imports_declaration(rel_imp, page_b, Path::new("/ws/src/b/data/index.js"), "foo"),
        ImportMatch::None
    );

    let mask = mask_executable_code(astro_text, caller);
    let masked = masked_code_string(astro_text, &mask);
    let lines: Vec<&str> = astro_text.lines().collect();
    let mut uses = Vec::new();
    let mut line_start = 0usize;
    for (idx, line) in astro_text.split('\n').enumerate() {
        for (byte_in_line, _) in line.match_indices("caseStudies") {
            let off = line_start + byte_in_line;
            if mask[off..off + "caseStudies".len()].iter().all(|&b| b)
                && !is_occurrence_shadowed(&masked, &lines, idx, off, "caseStudies")
            {
                uses.push(idx + 1);
            }
        }
        line_start += line.len() + 1;
    }
    assert_eq!(uses, vec![4, 7, 7, 12, 12]);

    let vue_text = "<template><button title=\"foo\" :prop=\"foo\" @click=\"foo()\">{{ foo }}</button></template>";
    let vue_mask = mask_executable_code(vue_text, Path::new("/ws/App.vue"));
    let vue_foos: Vec<bool> = vue_text
        .match_indices("foo")
        .map(|(off, _)| vue_mask[off])
        .collect();
    assert_eq!(vue_foos, vec![false, true, true, true]);

    let py_text = "# foo in comment\nmsg = f\"literal foo {foo()}\"\n";
    let py_mask = mask_executable_code(py_text, Path::new("/ws/app.py"));
    let py_foos: Vec<bool> = py_text
        .match_indices("foo")
        .map(|(off, _)| py_mask[off])
        .collect();
    assert_eq!(py_foos, vec![false, false, true]);
}

#[test]
fn nested_git_worktree_is_excluded_from_source_files_and_worktree_check() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::write(root.join(".git"), "gitdir: /tmp/main\n").unwrap();
    let src_dir = root.join("src");
    std::fs::create_dir_all(&src_dir).unwrap();
    let main_file = src_dir.join("app.ts");
    std::fs::write(&main_file, "export const x = 1;\n").unwrap();

    let nested_wt = root.join(".prod/worktrees/wt-123");
    std::fs::create_dir_all(nested_wt.join("src")).unwrap();
    std::fs::write(nested_wt.join(".git"), "gitdir: /tmp/wt-123\n").unwrap();
    let wt_file = nested_wt.join("src/app.ts");
    std::fs::write(&wt_file, "export const x = 1;\n").unwrap();

    assert!(!crate::tools::symbols::is_in_nested_git_worktree(
        root, &main_file
    ));
    assert!(crate::tools::symbols::is_in_nested_git_worktree(
        root, &wt_file
    ));

    let files: Vec<_> = crate::tools::symbols::source_files(root).collect();
    assert!(files.contains(&main_file));
    assert!(!files.contains(&wt_file));
}

#[test]
fn resolve_file_path_preserves_external_toolchain_and_maps_remote_mirror() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("my-repo");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/lib.rs"), "pub fn f() {}\n").unwrap();

    let external = "/opt/rustup/toolchains/stable/lib/rustlib/src/rust/library/core/src/error.rs";
    assert_eq!(
        crate::tools::compile_gate::resolve_file_path(&root, external),
        std::path::PathBuf::from(external)
    );

    let name = crate::sync::workspace_identity(&root).name;
    let mirror = format!("/srv/prod-code/workspaces/{name}/src/lib.rs");
    assert_eq!(
        crate::tools::compile_gate::resolve_file_path(&root, &mirror),
        root.join("src/lib.rs")
    );
}

#[test]
fn nested_swift_project_and_swift_declarations_work_at_deep_paths() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"root\"\n").unwrap();
    let swift_pkg = root.join("apps/macos/Sources/AppPkg");
    let deep_dir = swift_pkg.join("Features/Terminal/Views/Components/Rows");
    std::fs::create_dir_all(&deep_dir).unwrap();
    std::fs::write(
        swift_pkg.join("Package.swift"),
        "// swift-tools-version: 6.0\n",
    )
    .unwrap();
    let swift_file = deep_dir.join("GhosttyTerminalNSView.swift");
    std::fs::write(
        &swift_file,
        "import AppKit\nfinal class GhosttyTerminalNSView: NSView {}\nextension GhosttyTerminalNSView {}\n",
    )
    .unwrap();

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    let nested = crate::tools::symbols::projects_naming(
        &mut crate::tools::symbols::FileProjects::new(root),
        "GhosttyTerminalNSView",
        deadline,
    );
    assert!(nested.iter().any(|(rep, subpath, engine)| {
        rep == &swift_file && subpath == "apps/macos/Sources/AppPkg" && *engine == "swift"
    }));
    assert!(
        crate::tools::symbols::declared_at(
            "final class GhosttyTerminalNSView: NSView {",
            "GhosttyTerminalNSView"
        )
        .is_some()
    );
    assert!(
        crate::tools::symbols::declared_at(
            "extension GhosttyTerminalNSView {",
            "GhosttyTerminalNSView"
        )
        .is_some()
    );
}

#[test]
fn swift_extension_nested_types_and_qualified_uses_are_not_shadowed() {
    let swift_file = Path::new("/ws/swift/Sources/TakoApp/_TakoShim/Tako+CrabView.swift");
    let text = "\
import AppKit

extension Tako {
    final class CrabView: NSView {}

    final class CrabTabBinding {
        private let crabView = CrabView()
        private let qualified = Tako.CrabView()
    }

    enum CrabPainter {
        static func paint(_ view: CrabView) {}
    }
}

extension Tako.CrabView {
    func refresh() {
        Tako.CrabPainter.paint(self)
    }
}
";
    let mask = mask_executable_code(text, swift_file);
    let masked = masked_code_string(text, &mask);
    let lines: Vec<&str> = text.lines().collect();

    let find_non_shadowed_lines = |symbol: &str, decl_line_1based: usize| -> Vec<usize> {
        let mut out = Vec::new();
        let mut line_start = 0usize;
        for (idx, line) in text.split('\n').enumerate() {
            for (byte_in_line, _) in line.match_indices(symbol) {
                if idx + 1 == decl_line_1based {
                    continue;
                }
                let off = line_start + byte_in_line;
                if mask[off..off + symbol.len()].iter().all(|&b| b)
                    && !is_occurrence_shadowed(&masked, &lines, idx, off, symbol)
                {
                    out.push(idx + 1);
                }
            }
            line_start += line.len() + 1;
        }
        out
    };

    assert_eq!(find_non_shadowed_lines("CrabView", 4), vec![7, 8, 12, 16]);
    assert_eq!(find_non_shadowed_lines("CrabPainter", 11), vec![18]);
}

/// A name at an LSP column, counted in UTF-16 code units: `$value`, a Swift operator, and a name
/// after supplementary characters; a position on punctuation is still on no name (#1419).
#[test]
fn name_at_reads_utf16_columns_and_names_that_start_with_punctuation() {
    use super::across::name_at;
    assert_eq!(name_at("const $value = 1;", 7).as_deref(), Some("$value"));
    assert_eq!(
        name_at("static func <~> (a: A, b: A) -> A", 13).as_deref(),
        Some("<~>")
    );
    let line = "let s = \"😀😀\"; ab";
    let col = line[..line.find("ab").unwrap()].encode_utf16().count() as u32 + 1;
    assert_eq!(name_at(line, col).as_deref(), Some("ab"));
    assert_eq!(
        name_at("f(a, b);", 2),
        Some("f".to_string()),
        "just after a name"
    );
    assert_eq!(name_at("f( a);", 3), None);
}

#[test]
fn multi_target_deadline_honors_short_budget_and_caps_long_budget() {
    let started = tokio::time::Instant::now();
    assert_eq!(
        super::multi_target::multi_target_deadline(
            &serde_json::json!({ "budget_ms": 250 }),
            started
        ),
        started + std::time::Duration::from_millis(250)
    );
    assert_eq!(
        super::multi_target::multi_target_deadline(
            &serde_json::json!({ "budget_ms": 30_000 }),
            started
        ),
        started + super::multi_target::MULTI_TARGET_REF_BUDGET
    );
}

#[tokio::test]
async fn expired_multi_target_deadline_returns_partial_guidance_without_querying() {
    use std::collections::HashSet;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"references_fixture\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    let declaration = root.join("src/lib.rs");
    std::fs::write(&declaration, "pub fn common_helper() {}\n").unwrap();
    let mut seen_locs = HashSet::new();
    let mut seen_files = HashSet::new();
    let mut all_locs = Vec::new();
    let mut unindexed_callers = Vec::new();

    let note = super::multi_target::collect_multi_target_references(
        std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
        root,
        &declaration,
        1,
        8,
        "common_helper",
        false,
        true,
        &mut seen_locs,
        &mut seen_files,
        &mut all_locs,
        &mut unindexed_callers,
        tokio::time::Instant::now(),
    )
    .await
    .expect("the expired scan explains that its result is partial");
    assert!(note.contains("partial references"), "{note}");
    assert!(all_locs.is_empty());
}

/// The first answer of Rust Intelligence has the uses of one crate. A file that several tests take
/// in with `mod` has some in each of them, and another Cargo workspace has a server of its own.
#[tokio::test]
async fn every_crate_that_has_the_declaring_file_is_asked_for_its_uses() {
    use prod_code_testkit::{ScriptedGateway, Workspace, answers};
    let use_it = "fn f() { crate::a::take(); }\n";
    let more = format!("{use_it}{use_it}{use_it}");
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n[workspace]\nexclude = [\"fuzz\"]\n",
        ),
        ("src/a.rs", "pub fn take() {}\n"),
        ("src/b.rs", use_it),
        ("src/c.rs", use_it),
        (
            "fuzz/Cargo.toml",
            "[package]\nname = \"fuzz\"\nversion = \"0.1.0\"\n[workspace]\n",
        ),
        ("fuzz/src/main.rs", &more),
    ]);
    let (a, b, fuzz) = (
        ws.path("src/a.rs"),
        ws.path("src/b.rs"),
        ws.path("fuzz/src/main.rs"),
    );
    for (capabilities, asked) in [
        (
            answers::ridx_capabilities(),
            vec!["a.rs", "c.rs", "main.rs"],
        ),
        (serde_json::Value::Null, vec!["a.rs", "c.rs", "main.rs"]),
    ] {
        let at = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (seen, a, b, fuzz) = (at.clone(), a.clone(), b.clone(), fuzz.clone());
        let gateway = ScriptedGateway::start(move |method, params| match method {
            "prod-code/capabilities" => capabilities.clone(),
            "textDocument/references" => {
                let uri = params["textDocument"]["uri"].as_str().unwrap().to_string();
                let is_in_fuzz = uri.contains("/fuzz/");
                seen.lock()
                    .unwrap()
                    .push(uri.rsplit('/').next().unwrap().to_string());
                match is_in_fuzz {
                    true => answers::locations(&fuzz, &[(1, 20), (2, 20), (3, 20)]),
                    false => answers::locations(&b, &[(1, 20)]),
                }
            }
            "textDocument/definition" => answers::locations(&a, &[(1, 8)]),
            _ => serde_json::Value::Null,
        })
        .await;
        let args = serde_json::json!({ "path": "src/a.rs", "line": 1, "character": 8 });
        let result = super::handle_references(gateway.addr(), &ws.root(), &args)
            .await
            .unwrap();
        let crate::protocol::McpContentItem::Text { text } = &result.content[0];
        assert!(text.contains("src/b.rs:1:20"), "{text}");
        // One use in each file of the other workspace was all that was told of it.
        let of_fuzz = (1..=3).all(|line| text.contains(&format!("fuzz/src/main.rs:{line}:20")));
        assert!(of_fuzz, "{text}");
        let mut at = at.lock().unwrap().clone();
        at.sort();
        assert_eq!(at, asked, "{text}");
    }
}

/// A cold Swift server can take the whole budget on its first answer, so the scan starts with
/// none left. The declaring file's own uses are still recorded from its text, as they are when
/// there is time (#1135); before, the answer was "No references found" with a call two screens
/// up in the same file (#2008).
#[tokio::test]
async fn an_expired_scan_still_records_the_uses_in_a_swift_declaring_file() {
    use std::collections::HashSet;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::write(
        root.join("Package.swift"),
        "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"P\", targets: [.target(name: \"P\")])\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.join("Sources/P")).unwrap();
    let declaration = root.join("Sources/P/Presentation.swift");
    std::fs::write(
        &declaration,
        "enum Presentation {\n    static func scan() {\n        present(1)\n    }\n    private static func present(_ n: Int) {}\n}\n",
    )
    .unwrap();
    let mut seen_locs = HashSet::new();
    let mut seen_files = HashSet::new();
    let mut all_locs = Vec::new();
    let mut unindexed_callers = Vec::new();

    let note = super::multi_target::collect_multi_target_references(
        std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
        root,
        &declaration,
        5,
        25,
        "present",
        false,
        true,
        &mut seen_locs,
        &mut seen_files,
        &mut all_locs,
        &mut unindexed_callers,
        tokio::time::Instant::now(),
    )
    .await
    .expect("the expired scan still says its result is partial");
    assert!(note.contains("partial references"), "{note}");
    assert_eq!(all_locs.len(), 1, "{all_locs:?}");
    assert_eq!(all_locs[0]["range"]["start"]["line"], 2, "{all_locs:?}");
}

/// A scan that starts with no time left says its answer is partial even when the Swift
/// declaring file holds no use of the name besides the declaration.
#[tokio::test]
async fn an_expired_scan_with_no_use_in_the_declaring_file_is_still_partial() {
    use std::collections::HashSet;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::write(
        root.join("Package.swift"),
        "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"P\", targets: [.target(name: \"P\")])\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.join("Sources/P")).unwrap();
    let declaration = root.join("Sources/P/Lonely.swift");
    std::fs::write(
        &declaration,
        "enum Lonely {\n    static func alone() {}\n}\n",
    )
    .unwrap();
    let mut seen_locs = HashSet::new();
    let mut seen_files = HashSet::new();
    let mut all_locs = Vec::new();
    let mut unindexed_callers = Vec::new();

    let note = super::multi_target::collect_multi_target_references(
        std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
        root,
        &declaration,
        2,
        17,
        "alone",
        false,
        true,
        &mut seen_locs,
        &mut seen_files,
        &mut all_locs,
        &mut unindexed_callers,
        tokio::time::Instant::now(),
    )
    .await
    .expect("an expired scan is partial");
    assert!(note.contains("partial references"), "{note}");
    assert!(all_locs.is_empty());
}
