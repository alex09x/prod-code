/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The checkout a new submodule is added to, and what a clean, linked report is (#2117).

use prod_code_mcp::diagnostics::{DiagnosticsReport, diagnostics};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Rust name-resolution error codes and the wording that goes with them.
const RESOLUTION_CODES: [&str; 5] = ["E0432", "E0412", "E0433", "E0425", "E0583"];
const RESOLUTION_TEXT: [&str; 5] = [
    "unresolved import",
    "cannot find",
    "could not find",
    "failed to resolve",
    "file not found for module",
];

#[derive(Clone, Copy, Debug)]
pub enum Place {
    /// `app/src/inner/`, declared from `lib.rs` as an ordinary module.
    InCrate,
    /// `shared/engine/`, outside the crate directory, `#[path]`-included from `lib.rs`.
    OutsideByPath,
}

impl Place {
    pub fn dir(self) -> &'static str {
        match self {
            Place::InCrate => "app/src/inner",
            Place::OutsideByPath => "shared/engine",
        }
    }
}

const PARENT: &str = "pub mod left;\npub mod right;\npub struct Base;\n";
pub const PARENT_EDITED: &str = concat!(
    "pub mod added;\npub mod left;\npub mod right;\n",
    "pub struct Base;\npub struct Extra(pub u32);\n",
);
const LEFT: &str = "use super::Base;\npub fn left() -> Base {\n    Base\n}\n";
pub const LEFT_EDITED: &str = concat!(
    "use super::added::{Added, make};\nuse super::{Base, Extra};\n",
    "pub fn left() -> Base {\n    Base\n}\n",
    "pub fn left_added() -> Added {\n    make()\n}\n",
    "pub fn left_extra() -> Extra {\n    Extra(1)\n}\n",
);
const RIGHT: &str = "use super::Base;\npub fn right() -> Base {\n    Base\n}\n";
pub const RIGHT_EDITED: &str = concat!(
    "use super::Extra;\nuse super::added::Added;\n",
    "pub fn right(added: Added) -> u32 {\n    added.0 + Extra(2).0\n}\n",
    "pub fn right_built() -> super::added::Added {\n    super::added::make()\n}\n",
);
pub const ADDED: &str = concat!(
    "pub struct Added(pub u32);\npub fn make() -> Added {\n    Added(7)\n}\n",
    "#[cfg(test)]\nmod tests {\n    #[test]\n    fn added_module_makes_seven() {\n",
    "        assert_eq!(super::make().0, 7);\n    }\n}\n",
);

/// A committed two-member layout: the crate `app` and, beside it, `shared/` that only `app`'s
/// `lib.rs` reaches through `#[path]`.
pub fn checkout() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("checkout dir");
    let root = std::fs::canonicalize(dir.path()).expect("canonical root");
    let workspace = "[workspace]\nmembers = [\"app\"]\nresolver = \"2\"\n";
    let package = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    let lib = "pub mod inner;\n#[path = \"../../shared/engine/mod.rs\"]\npub mod engine;\n";
    write(&root, "Cargo.toml", workspace);
    write(&root, "app/Cargo.toml", package);
    write(&root, ".gitignore", "target/\n");
    write(&root, "app/src/lib.rs", lib);
    for place in [Place::InCrate, Place::OutsideByPath] {
        for (name, text) in [("mod.rs", PARENT), ("left.rs", LEFT), ("right.rs", RIGHT)] {
            write(&root, &format!("{}/{name}", place.dir()), text);
        }
    }
    let identity = ["-c", "user.email=test@example.invalid"];
    let commit: [&[&str]; 3] = [&["init", "-q"], &["add", "-A"], &["commit", "-qm", "base"]];
    for args in commit {
        let status = Command::new("git")
            .args(identity)
            .args(["-c", "user.name=test"])
            .args(args)
            .current_dir(&root)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("git runs");
        assert!(status.success(), "git {args:?}");
    }
    (dir, root)
}

pub fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).expect("fixture parent");
    std::fs::write(path, text).expect("write fixture file");
}

/// Everything wrong with a report that should be clean and linked to the crate.
pub fn problems(file: &str, report: &anyhow::Result<DiagnosticsReport>) -> Vec<String> {
    let report = match report {
        Ok(report) => report,
        Err(e) => return vec![format!("{file}: no report: {e:#}")],
    };
    let mut found = Vec::new();
    for d in &report.items {
        let code = d.code.as_deref().unwrap_or("");
        let lower = d.message.to_lowercase();
        let resolution =
            RESOLUTION_CODES.contains(&code) || RESOLUTION_TEXT.iter().any(|t| lower.contains(t));
        if code == "unlinked-file" {
            found.push(format!("{file}: not linked to the crate: {}", d.message));
        } else if resolution {
            found.push(format!("{file}:{}: [{code}] {}", d.line, d.message));
        } else if d.severity == "error" {
            found.push(format!("{file}:{}: error [{code}] {}", d.line, d.message));
        }
    }
    if report.errors != 0 && found.is_empty() {
        let errors = report.errors;
        found.push(format!("{file}: {errors} error(s) counted: {report:?}"));
    }
    found
}

/// A misspelled `use` in the same crate is a genuine, plainly worded error.
pub async fn positive_control(addr: SocketAddr, root: &Path, left: &str) {
    let typo = LEFT_EDITED.replace("super::added::", "super::addded::");
    write(root, left, &typo);
    let report = diagnostics(addr, root, Path::new(left))
        .await
        .expect("a report for the misspelled import");
    let typo: Vec<_> = report
        .items
        .iter()
        .filter(|d| d.severity == "error" && d.message.contains("addded"))
        .collect();
    assert!(
        report.errors > 0 && !typo.is_empty(),
        "a misspelled `use` is reported as an error: {report:?}"
    );
    for d in typo {
        let note = d.note.as_deref().unwrap_or("");
        let words = format!("{} {note}", d.message).to_lowercase();
        assert!(
            d.code.as_deref() == Some("E0432") || words.contains("unresolved import"),
            "the misspelling is reported as an unresolved import: {d:?}"
        );
        assert!(
            !words.contains("stale") && !words.contains("index"),
            "a genuine error carries no stale-index wording: {d:?}"
        );
    }
    write(root, left, LEFT_EDITED);
}
