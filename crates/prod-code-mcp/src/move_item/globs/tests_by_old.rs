/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! The item is shown by the module that it leaves.

use super::*;

/// The files after a move of `item`, called `take`, from `src/a.rs` to `src/c.rs`.
fn follows(item: &str, lib: &str, more: &[(&str, &str)]) -> BTreeMap<String, String> {
    let a = format!("{item}{STAY}");
    let mut files = vec![
        ("src/a.rs", a.as_str()),
        ("src/c.rs", ""),
        ("src/lib.rs", lib),
    ];
    files.extend(more);
    let (after, lost) = followed(&files, ("", ""));
    assert_eq!(lost, Vec::<String>::new());
    after
}

/// Another trait, a fallback for other builds: the line beside the star could not stand there.
#[test]
fn the_old_module_shows_the_item_where_the_name_can_be_taken() {
    let by_old = |cfg: &str| format!("{cfg}pub use crate::c::take;\n");
    for (lib, more) in [
        // The one of the two is a derive.
        (
            "mod a;\nmod c;\npub use a::*;\npub use shop_derive::take;\n",
            vec![],
        ),
        (
            "mod a;\nmod c;\n#[cfg(feature = \"std\")]\npub use a::*;\n#[cfg(not(feature = \"std\"))]\npub struct take;\n",
            vec![],
        ),
        (
            "mod a;\nmod b;\nmod c;\n#[cfg(unix)]\npub use a::*;\n#[cfg(not(unix))]\npub use b::take;\n",
            vec![("src/b.rs", "use std::mem;\npub struct take;\n")],
        ),
        // The module has another name for the star.
        (
            "mod a;\nmod c;\nuse a as numbers;\npub use numbers::*;\n",
            vec![],
        ),
        (
            "mod a;\nmod c;\nmod p;\npub use a as numbers;\n",
            vec![("src/p.rs", "pub use crate::numbers::*;\n")],
        ),
    ] {
        let item = "pub struct take;\n";
        let mut files = vec![("src/a.rs", item), ("src/c.rs", ""), ("src/lib.rs", lib)];
        files.extend(more);
        let ws = Workspace::new(&[("Cargo.toml", MANIFEST)]);
        for (file, text) in &files {
            ws.write(file, text);
        }
        let (from, to) = (ws.path("src/a.rs"), ws.path("src/c.rs"));
        let graph = Graph::load(&ws.root(), &from).unwrap();
        let owners = [&from, &to].map(|it| graph.owners(it, None).unwrap());
        let moved = Moved::new(&graph, (&owners[0], &owners[1]), "take", (item, 1)).unwrap();
        let mut texts = BTreeMap::from([(from.clone(), String::new()), (to, item.to_string())]);
        let done = moved.follow(&mut texts, false);
        assert_eq!(done.added.len(), 1, "{lib}");
        assert_eq!(texts[&from], by_old(""), "{lib}");
    }
    // Another thing of the name, which is no function.
    let lib = "mod a;\nmod b;\nmod c;\npub use a::*;\npub use b::take;\n";
    let b = ("src/b.rs", "use std::mem;\npub mod take {}\n");
    let after = follows(TAKE, lib, &[b]);
    assert_eq!(
        after["src/lib.rs"],
        lib.replace("a::*;\n", "a::*;\npub use crate::c::take;\n")
    );
    // One module name with a file for each build.
    let lib = "#[cfg(unix)]\n#[path = \"a.rs\"]\nmod imp;\n#[cfg(not(unix))]\n#[path = \"b.rs\"]\nmod imp;\nmod c;\npub use imp::*;\n";
    let after = follows(TAKE, lib, &[("src/b.rs", TAKE)]);
    assert_eq!(after.keys().collect::<Vec<_>>(), ["src/a.rs"]);
    assert_eq!(after["src/a.rs"], format!("{}\n{STAY}", by_old("")));
}

#[test]
fn a_line_has_the_conditions_of_the_item() {
    let item = "#[cfg(unix)]\npub fn take() {}\n";
    let parent = format!("mod child;\nuse std::mem;\n{item}{STAY}");
    let files = [
        ("src/a/mod.rs", parent.as_str()),
        ("src/a/child.rs", ""),
        ("src/lib.rs", "mod a;\npub use a::*;\n"),
    ];
    let (after, _) = followed(&files, ("", ""));
    assert_eq!(
        after["src/a/mod.rs"],
        format!("mod child;\nuse std::mem;\n#[cfg(unix)]\npub use crate::a::child::take;\n{STAY}")
    );
    // The child is shown already, and others go by the path.
    let shown = parent.replace("mod child;\n", "mod child;\npub use child::*;\n");
    let ws = Workspace::new(&[("Cargo.toml", MANIFEST), files[1], files[2]]);
    ws.write("src/a/mod.rs", &shown);
    let (from, to) = (ws.path("src/a/mod.rs"), ws.path("src/a/child.rs"));
    let graph = Graph::load(&ws.root(), &from).unwrap();
    let owners = [&from, &to].map(|it| graph.owners(it, None).unwrap());
    let moved = Moved::new(&graph, (&owners[0], &owners[1]), "take", (&shown, 5)).unwrap();
    let mut texts = BTreeMap::from([(from, shown.replace(item, "")), (to, item.to_string())]);
    assert_eq!(moved.follow(&mut texts, true), Followed::default());
}

#[test]
fn a_private_child_is_shown_by_its_parent() {
    let parent = |uses: &str| {
        let parent = format!("mod child;\n{uses}{TAKE}{STAY}");
        let files = [
            ("src/a/mod.rs", parent.as_str()),
            ("src/a/child.rs", ""),
            ("src/lib.rs", "mod a;\npub use a::*;\n"),
        ];
        followed(&files, ("", ""))
    };
    assert_eq!(parent("pub use child::*;\n"), Default::default());
    let (after, _) = parent("use std::mem;\n");
    assert_eq!(after.len(), 1, "{after:?}");
    assert_eq!(
        after["src/a/mod.rs"],
        format!("mod child;\nuse std::mem;\npub use crate::a::child::take;\n{STAY}")
    );
    // The old module cannot name it either.
    let files = [
        ("src/a.rs", TAKE),
        ("src/x/c.rs", ""),
        ("src/x/mod.rs", "mod c;\n"),
        ("src/lib.rs", "mod a;\nmod x;\npub use a::*;\n"),
    ];
    let (after, lost) = followed(&files, ("", ""));
    assert_eq!((after.len(), lost), (0, vec!["src/lib.rs".to_string()]));
}

/// The usual way to split a file. Who had the item from it was sent to a module that is closed.
#[test]
fn a_path_to_the_item_stays_where_it_still_leads_there() {
    let item = "pub(crate) fn take() {}\n";
    let old = format!("mod child;\nuse std::mem;\n{item}{STAY}");
    let ws = Workspace::new(&[
        ("Cargo.toml", MANIFEST),
        (
            "src/lib.rs",
            "mod a;\nmod b;\nmod x;\npub(crate) use a::*;\npub use b::other;\n",
        ),
        ("src/a/mod.rs", &old),
        ("src/a/child.rs", ""),
        (
            "src/b.rs",
            "use crate::a::{stay, take};\npub fn other() {\n    take();\n    stay();\n}\n",
        ),
        (
            "src/x.rs",
            "pub(crate) use crate::a::take;\nfn f() {\n    crate::x::take();\n    crate::take();\n}\n",
        ),
    ]);
    let (from, to) = (ws.path("src/a/mod.rs"), ws.path("src/a/child.rs"));
    let graph = Graph::load(&ws.root(), &from).unwrap();
    let owners = [&from, &to].map(|it| graph.owners(it, None).unwrap());
    let moved = Moved::new(&graph, (&owners[0], &owners[1]), "take", (&old, 3)).unwrap();
    let sources = moved.sources(&BTreeMap::new());
    let keeps = |file: &str, place: &str| {
        let text = ws.read(file);
        let at = text.find(place).unwrap() + place.len() - "take".len();
        let source = moved.source(&ws.path(file), text).unwrap();
        moved.keeps(&sources, &source, at)
    };
    assert_eq!(keeps("src/b.rs", "{stay, take"), Some(Kept::ByOld));
    assert_eq!(keeps("src/x.rs", "crate::a::take"), Some(Kept::ByOld));
    assert_eq!(keeps("src/x.rs", "crate::x::take"), Some(Kept::ByOther));
    // The star is one for the crate alone, and gets no line.
    assert_eq!(keeps("src/x.rs", "crate::take"), None);
    assert_eq!(keeps("src/b.rs", "    take"), None);
    let new = old.replace(item, "");
    let mut texts = BTreeMap::from([(from.clone(), new.clone())]);
    let done = moved.follow(&mut texts, true);
    let line = "pub(crate) use crate::a::child::take;";
    assert_eq!(done.added, [(from.clone(), line.to_string())]);
    assert_eq!(
        texts[&from],
        new.replace("mem;\n", &format!("mem;\n{line}\n"))
    );
    // Its own import is that line.
    let own = new.replace("mem;\n", "mem;\nuse crate::a::child::take;\n");
    let mut texts = BTreeMap::from([(from.clone(), own.clone())]);
    moved.follow(&mut texts, true);
    assert_eq!(
        texts[&from],
        own.replace("use crate::a", "pub(crate) use crate::a")
    );
}
