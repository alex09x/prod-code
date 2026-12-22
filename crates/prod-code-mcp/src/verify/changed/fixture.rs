/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A checkout with a Rust workspace, two Go modules, a Python package and two JavaScript projects
//! that share contracts.

use super::*;
use std::path::Path;
use std::process::Command;

const FILES: &[(&str, &str)] = &[
    ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
    ("Cargo.lock", ""),
    (
        "crates/core/Cargo.toml",
        "[package]\nname = \"core-lib\"\nversion = \"0.1.0\"\n",
    ),
    ("crates/core/src/lib.rs", ""),
    (
        "crates/core/build.rs",
        "fn main() { gen(\"../../spec/api.proto\"); }\n",
    ),
    (
        "crates/app/Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\ncore-lib = { path = \"../core\" }\n",
    ),
    ("crates/app/src/lib.rs", ""),
    ("crates/app/tests/smoke.rs", ""),
    (
        "crates/other/Cargo.toml",
        "[package]\nname = \"other\"\nversion = \"0.1.0\"\n",
    ),
    ("crates/other/src/lib.rs", ""),
    ("svc-a/go.mod", "module example.com/a\n"),
    ("svc-a/internal/calc/calc.go", "package calc\n"),
    ("svc-a/internal/calc/nested/n.go", "package nested\n"),
    (
        "svc-a/internal/api/api.pb.go",
        "// source: spec/api.proto\npackage api\n",
    ),
    (
        "svc-a/cmd/main.go",
        "package main\nimport \"example.com/a/internal/calc\"\n",
    ),
    ("svc-b/go.mod", "module example.com/b\n"),
    ("svc-b/internal/calc/calc.go", "package calc\n"),
    (
        "analytics/pyproject.toml",
        "[tool.ruff]\n[tool.pytest.ini_options]\n",
    ),
    ("analytics/model.py", ""),
    ("analytics/other.py", ""),
    ("analytics/tests/test_model.py", ""),
    (
        "analytics/tests/test_schema.py",
        "SCHEMA = 'spec/order.schema.json'\n",
    ),
    ("web/package.json", "{\"scripts\":{\"test\":\"bun test\"}}"),
    ("web/bun.lock", ""),
    ("web/src/page.ts", ""),
    ("web/src/page.test.ts", ""),
    ("web/src/other.test.ts", ""),
    (
        "shop/package.json",
        "{\"devDependencies\":{\"vitest\":\"3\",\"eslint\":\"9\"}}",
    ),
    ("shop/tsconfig.json", "{}"),
    ("shop/src/cart.ts", ""),
    ("native/CMakeLists.txt", "project(native C)\n"),
    ("native/.clang-format", ""),
    ("native/src/n.c", ""),
    ("ios/Package.swift", ""),
    ("ios/Sources/Core/a.swift", ""),
    ("ios/Tests/CoreTests/t.swift", ""),
    ("spec/api.proto", "syntax = \"proto3\";\n"),
    ("spec/order.schema.json", "{}"),
    ("spec/unused.graphql", ""),
    ("README.md", "spec/api.proto\n"),
];

pub(super) struct Checkout(pub(super) tempfile::TempDir);

impl Checkout {
    pub(super) fn new() -> Self {
        let checkout = Self(tempfile::tempdir().unwrap());
        for (path, text) in FILES {
            checkout.write(path, text);
        }
        checkout.git(&["init", "-q"]);
        checkout.commit();
        checkout
    }

    pub(super) fn root(&self) -> &Path {
        self.0.path()
    }

    pub(super) fn write(&self, path: &str, text: &str) {
        let path = self.root().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    pub(super) fn git(&self, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(self.root())
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .status();
        assert!(status.unwrap().success(), "{args:?}");
    }

    pub(super) fn commit(&self) {
        self.git(&["add", "."]);
        self.git(&["commit", "-qm", "state"]);
    }

    pub(super) fn plan(&self, files: &[&str], change: impl FnOnce(&mut Request)) -> Plan {
        let files: Vec<_> = files
            .iter()
            .map(|path| ChangedFile {
                path: path.to_string(),
                gone: !self.root().join(path).exists(),
            })
            .collect();
        let mut request = Request {
            edited: files.iter().map(|file| file.path.clone()).collect(),
            files,
            checks: vec![VerifyKind::Test],
            scope: Scope::Affected,
            dependents: false,
            filter: None,
        };
        change(&mut request);
        plan(&std::fs::canonicalize(self.root()).unwrap(), &request)
    }
}
