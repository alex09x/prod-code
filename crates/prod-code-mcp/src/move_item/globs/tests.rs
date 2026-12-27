/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::*;
use prod_code_testkit::Workspace;

#[path = "tests_by_old.rs"]
mod by_old;

const MANIFEST: &str = "[package]\nname = \"shop\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const TAKE: &str = "pub fn take() {}\n";
const STAY: &str = "pub fn stay() {}\n";

/// The files with a line for `take` after its move between the first two of `files`, and those that
/// lost it. In the others the move has written `new` in place of `old` already.
fn followed(
    files: &[(&str, &str)],
    (old, new): (&str, &str),
) -> (BTreeMap<String, String>, Vec<String>) {
    let mut all = vec![("Cargo.toml", MANIFEST)];
    if files.iter().any(|(file, _)| file.ends_with("Cargo.toml")) {
        all.clear();
    }
    all.extend(files);
    let ws = Workspace::new(&all);
    let (from, to) = (ws.path(files[0].0), ws.path(files[1].0));
    let graph = Graph::load(&ws.root(), &from).unwrap();
    let mut before = BTreeMap::new();
    for (file, text) in files.iter().filter(|(file, _)| file.ends_with(".rs")) {
        let text = match *file {
            _ if old.is_empty() || *file == files[0].0 || *file == files[1].0 => text.to_string(),
            _ => text.replace(old, new),
        };
        before.insert(ws.path(file), text);
    }
    let source = before[&from].clone();
    let at = source.find("pub fn take").unwrap();
    let line = source[..at].matches('\n').count() as u32 + 1;
    let item = rust_syntax::item_at(&source, line, None, ra_ap_syntax::Edition::CURRENT).unwrap();
    let start = rust_syntax::range(&item).start;
    let text = item.text().to_string();
    before.insert(from.clone(), source.replacen(&format!("{text}\n"), "", 1));
    before.insert(to.clone(), format!("{}{text}\n", before[&to]));
    assert!(source[start..].starts_with(&text));
    let mut after = before.clone();
    let owners = [&from, &to].map(|it| graph.owners(it, None).unwrap());
    let moved = Moved::new(&graph, (&owners[0], &owners[1]), "take", (&source, line));
    let done = moved.unwrap().follow(&mut after, false);
    let called = |file: &PathBuf| {
        let file = file.strip_prefix(ws.root()).unwrap().to_string_lossy();
        file.replace('\\', "/")
    };
    after.retain(|file, text| before.get(file) != Some(text));
    let told: BTreeSet<_> = done.added.iter().map(|(file, _)| called(file)).collect();
    let after: BTreeMap<_, _> = after
        .into_iter()
        .map(|(it, text)| (called(&it), text))
        .collect();
    assert_eq!(told, after.keys().cloned().collect());
    (after, done.lost.iter().map(called).collect())
}

/// `src/lib.rs` after a move from `src/a.rs` to `src/c.rs`, or `-` when nothing had to be added.
fn library(text: &str) -> String {
    library_with(text, ("use a::take;", "use crate::c::take;"))
}

/// The same when the move has written `new` in place of `old` there already.
fn library_with(text: &str, change: (&str, &str)) -> String {
    let a = format!("{TAKE}{STAY}");
    let files = [
        ("src/a.rs", a.as_str()),
        ("src/c.rs", ""),
        ("src/lib.rs", text),
    ];
    let (mut after, lost) = followed(&files, change);
    assert_eq!(lost, Vec::<String>::new());
    let library = after.remove("src/lib.rs").unwrap_or("-".to_string());
    assert!(after.is_empty(), "{after:?}");
    library
}

#[test]
fn a_star_gets_a_line_for_what_it_showed() {
    for (before, after) in [
        (
            "mod a;\nmod c;\n// All of it.\n#[doc(inline)]\npub use a::*; // and more\n\nfn x() {}\n",
            "mod a;\nmod c;\n// All of it.\n#[doc(inline)]\npub use a::*; // and more\n#[doc(inline)]\npub use crate::c::take;\n\nfn x() {}\n",
        ),
        // As rustfmt wraps a long group.
        (
            "mod a;\nmod c;\npub use a::{\n    stay as other,\n    *,\n};\n",
            "mod a;\nmod c;\npub use a::{\n    stay as other,\n    *,\n};\npub use crate::c::take;\n",
        ),
        // The text of the first one made the place of the second one wrong.
        (
            "mod a;\nmod c;\npub mod prelude {\n    // über\n    pub use crate::a::*;\n}\npub use a::*;\n",
            "mod a;\nmod c;\npub mod prelude {\n    // über\n    pub use crate::a::*;\n    pub use crate::c::take;\n}\npub use a::*;\npub use crate::c::take;\n",
        ),
        // The crate has it for itself too, or shows more of `c` to itself.
        (
            "mod a;\nmod c;\npub use a::*;\npub(crate) use c::*;\n",
            "mod a;\nmod c;\npub use a::*;\npub use crate::c::take;\npub(crate) use c::*;\n",
        ),
    ] {
        assert_eq!(library(before), after, "{before}");
        let crlf = |text: &str| text.replace('\n', "\r\n");
        let changed = library(&crlf(before));
        assert_eq!(changed, crlf(after), "{before}");
    }
}

/// `shop::take` was an error for other crates, and became a part of the library.
#[test]
fn an_import_that_hid_a_star_stays_private() {
    let text = "mod a;\nmod c;\nuse a::take;\n\npub use a::*;\n";
    assert_eq!(library(text), "-");
    assert_eq!(
        library(&text.replace("use a::take", "pub(crate) use a::take")),
        "-"
    );
    assert_eq!(
        library(&text.replace("pub use", "#[cfg(unix)]\npub use")),
        "-"
    );
    // The star shows it elsewhere.
    let prelude = format!("{text}pub mod prelude {{\n    pub use crate::a::*;\n}}\n");
    assert!(library(&prelude).contains("    pub use crate::a::*;\n    pub use crate::c::take;\n"));
    // Without the tests nothing hid it.
    let tests = text.replace("use a::take", "#[cfg(test)]\nuse a::take");
    assert!(library(&tests).contains("pub use crate::c::take;\n"));
}

/// The code of the library uses the item itself, and the move has just written an import for that.
#[test]
fn a_new_import_becomes_the_line_of_the_star() {
    let star = "pub use a::*;";
    let change = |cfg: &str| {
        let both = format!("use crate::c::take;\n{cfg}{star}");
        library_with(
            &format!("mod a;\nmod c;\n{cfg}{star}\n"),
            (&format!("{cfg}{star}"), &both),
        )
    };
    assert_eq!(
        change(""),
        "mod a;\nmod c;\npub use crate::c::take;\npub use a::*;\n"
    );
    assert_eq!(
        change("#[cfg(feature = \"std\")]\n"),
        "mod a;\nmod c;\n#[cfg(not(feature = \"std\"))]\nuse crate::c::take;\n#[cfg(feature = \"std\")]\npub use a::*;\n#[cfg(feature = \"std\")]\npub use crate::c::take;\n"
    );
}

#[test]
fn a_star_with_a_condition_gives_it_to_its_line() {
    // Without the feature the second star shows nothing.
    assert_eq!(
        library("mod a;\nmod c;\npub use a::*;\n#[cfg(feature = \"extra\")]\npub use c::*;\n"),
        "mod a;\nmod c;\npub use a::*;\npub use crate::c::take;\n#[cfg(feature = \"extra\")]\npub use c::*;\n"
    );
    // So does the item.
    let a = "#[cfg(unix)]\npub fn take() {}\n";
    let lib = "mod a;\nmod c;\npub use a::*;\n";
    let files = [("src/a.rs", a), ("src/c.rs", ""), ("src/lib.rs", lib)];
    let (after, _) = followed(&files, ("", ""));
    assert_eq!(
        after["src/lib.rs"],
        format!("{lib}#[cfg(unix)]\npub use crate::c::take;\n")
    );
}

/// These were refused: the name was there twice, or nobody could name its new place.
#[test]
fn a_star_that_still_shows_the_item_stays_alone() {
    for text in [
        "mod a;\nmod c;\npub use a::*;\npub use c::*;\n",
        "mod a;\nmod c;\npub use a::*;\npub use b::*;\nmod b {\n    pub use crate::c::take;\n}\n",
        // It has one of its own, which hides that of the star.
        "mod a;\nmod c;\npub use a::*;\npub fn take() {\n    a::take()\n}\n",
        "mod a;\nmod c;\npub use a::*;\npub use std::mem::take;\n",
        // Whoever uses it in the crate has the new path.
        "mod a;\nmod c;\npub(crate) use a::*;\nuse a::*;\n",
        "mod a;\nmod c;\n",
    ] {
        assert_eq!(library(text), "-", "{text}");
    }
    // A module is no function.
    let text = "mod a;\nmod c;\npub mod take {}\npub use a::*;\n";
    assert_eq!(library(text), format!("{text}pub use crate::c::take;\n"));
    // It moves up into the module that showed it.
    let take = format!("{TAKE}{STAY}");
    let files = [
        ("src/take.rs", take.as_str()),
        ("src/lib.rs", "mod take;\npub use take::*;\n"),
    ];
    assert_eq!(followed(&files, ("", "")).0.len(), 0);
}

#[test]
fn a_star_in_the_middle_of_a_line_gets_its_line_there() {
    assert_eq!(
        library("mod a;\nmod c;\npub mod prelude { pub use crate::a::*; }\n"),
        "mod a;\nmod c;\npub mod prelude { pub use crate::a::*; pub use crate::c::take; }\n"
    );
}

#[test]
fn another_crate_and_the_first_edition_have_their_own_paths() {
    let workspace = "[workspace]\nmembers = [\"core\", \"shop\"]\nresolver = \"2\"\n";
    let core = MANIFEST.replace("shop", "shop-core");
    let shop = format!("{MANIFEST}\n[dependencies]\nshop-core = {{ path = \"../core\" }}\n");
    let files = [
        ("core/src/a.rs", TAKE),
        ("core/src/c.rs", ""),
        ("core/src/lib.rs", "pub mod a;\npub mod c;\n"),
        ("shop/src/lib.rs", "pub use shop_core::a::*;\n"),
        ("Cargo.toml", workspace),
        ("core/Cargo.toml", core.as_str()),
        ("shop/Cargo.toml", shop.as_str()),
    ];
    let (after, _) = followed(&files, ("", ""));
    assert_eq!(
        after["shop/src/lib.rs"],
        "pub use shop_core::a::*;\npub use ::shop_core::c::take;\n"
    );
    let old = MANIFEST.replace("2021", "2015");
    let files = [
        ("src/a.rs", TAKE),
        ("src/c.rs", ""),
        (
            "src/lib.rs",
            "mod a;\nmod c;\npub mod prelude {\n    pub use a::*;\n}\n",
        ),
        ("Cargo.toml", old.as_str()),
    ];
    let (after, _) = followed(&files, ("", ""));
    assert_eq!(
        after["src/lib.rs"],
        "mod a;\nmod c;\npub mod prelude {\n    pub use a::*;\n    pub use crate::c::take;\n}\n"
    );
}
