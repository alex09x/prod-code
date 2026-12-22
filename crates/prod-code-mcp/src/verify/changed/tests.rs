/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Plans over the mixed checkout of `fixture.rs`.

use super::fixture::Checkout;
use super::*;

const ALL: [VerifyKind; 4] = [
    VerifyKind::Format,
    VerifyKind::Check,
    VerifyKind::Lint,
    VerifyKind::Test,
];

/// `project: command` of every check, without the launcher scripts.
fn lines(plan: &Plan) -> Vec<String> {
    let line = |check: &Check| {
        let command = match check.command.first().map(String::as_str) {
            Some("sh") => {
                let arguments = check.command.get(4..).unwrap_or_default();
                format!("{} {}", check.tool, arguments.join(" "))
            }
            _ => check.command.join(" "),
        };
        format!("{}: {}", check.project, command.trim_end())
    };
    plan.checks.iter().map(line).collect()
}

fn skipped(plan: &Plan) -> Vec<String> {
    let line = |skipped: &Skipped| {
        format!(
            "{} {} {}",
            skipped.project,
            skipped.check.label(),
            skipped.status
        )
    };
    plan.skipped.iter().map(line).collect()
}

#[test]
fn every_project_gets_its_own_narrow_test_run() {
    let checkout = Checkout::new();
    let changed = [
        "crates/other/src/lib.rs",
        "crates/other/src/lib.rs",
        "svc-a/internal/calc/calc.go",
        "svc-b/internal/calc/calc.go",
        "analytics/model.py",
        "web/src/page.ts",
        "shop/src/cart.ts",
        "native/src/n.c",
        "ios/Sources/Core/a.swift",
    ];
    let plan = checkout.plan(&changed, |_| {});
    assert_eq!(
        lines(&plan),
        [
            ".: mitts test -p other",
            "svc-a: go test -json ./internal/calc",
            "svc-b: go test -json ./internal/calc",
            "analytics: python3 -m pytest -q -rf tests/test_model.py",
            "shop: npx --no-install vitest related --run --reporter=verbose src/cart.ts",
            "web: bun test ./src/page.test.ts",
            "native: ctest",
            "ios: swift test --filter CoreTests",
        ]
    );
    assert_eq!(plan.paths.len(), 8, "a path named twice is one path");
    assert!(plan.paths.iter().all(|path| path.checks.len() == 1));
    let go: Vec<_> = plan
        .checks
        .iter()
        .filter(|check| check.language == "go")
        .collect();
    assert_eq!(
        (go[0].extent, &go[0].targets[0][..]),
        ("package", "./internal/calc")
    );
    // The unchanged package that imports svc-a's is named, and added on request.
    let open = plan.uncertain.join("\n");
    assert!(open.contains("go svc-a: cmd use(s)"), "{open}");
    let plan = checkout.plan(&changed[2..3], |request| request.dependents = true);
    assert_eq!(lines(&plan), ["svc-a: go test -json ./cmd ./internal/calc"]);
}

#[test]
fn format_check_and_lint_read_the_changed_files() {
    let checkout = Checkout::new();
    let changed = [
        "crates/core/src/lib.rs",
        "crates/other/src/lib.rs",
        "svc-a/internal/calc/calc.go",
        "analytics/model.py",
        "shop/src/cart.ts",
        "native/src/n.c",
        "ios/Sources/Core/a.swift",
    ];
    let plan = checkout.plan(&changed, |request| {
        request.checks = vec![VerifyKind::Format, VerifyKind::Check, VerifyKind::Lint];
    });
    assert_eq!(
        lines(&plan),
        [
            ".: cargo fmt -p core-lib -p other -- --check",
            ".: mitts check -p core-lib -p other --all-targets --message-format=json",
            ".: mitts clippy -p core-lib -p other --all-targets --message-format=json",
            "svc-a: gofmt internal/calc/calc.go",
            "svc-a: go build ./internal/calc",
            "svc-a: golangci-lint ./internal/calc",
            "analytics: ruff format --check model.py",
            "analytics: basedpyright --outputjson model.py",
            "analytics: ruff check model.py --output-format concise",
            "shop: npx --no-install tsc --noEmit --pretty false",
            "shop: npx --no-install eslint src/cart.ts -f json",
            "native: clang-format src/n.c",
            "native: cmake",
            "native: clang-tidy src/n.c",
            "ios: swift build --build-tests",
        ]
    );
    // Nothing is run in the name of a tool the project does not use.
    assert_eq!(
        skipped(&plan),
        [
            "shop format unsupported",
            "ios format unsupported",
            "ios lint unsupported"
        ]
    );
}

#[test]
fn a_contract_reaches_the_files_that_name_it() {
    let checkout = Checkout::new();
    let plan = checkout.plan(&["spec/api.proto"], |_| {});
    assert_eq!(
        lines(&plan),
        [
            ".: mitts test -p core-lib",
            "svc-a: go test -json ./internal/api",
        ]
    );
    let contract = &plan.paths[0];
    assert_eq!(contract.contract, Some("Protobuf"));
    assert_eq!(contract.checks, ["c1", "c2"]);
    let users: Vec<_> = plan
        .paths
        .iter()
        .filter(|path| path.uses.is_some())
        .collect();
    assert_eq!(users.len(), 2);
    assert!(
        plan.uncertain
            .iter()
            .any(|open| open.contains("does not is not found"))
    );

    let plan = checkout.plan(&["spec/order.schema.json"], |_| {});
    assert_eq!(
        lines(&plan),
        ["analytics: python3 -m pytest -q -rf tests/test_schema.py"]
    );
    let plan = checkout.plan(&["spec/unused.graphql"], |_| {});
    assert!(plan.checks.is_empty());
    assert_eq!(plan.paths[0].contract, Some("GraphQL"));
}

#[test]
fn a_file_that_left_still_has_its_owner() {
    let checkout = Checkout::new();
    let from = "svc-a/internal/calc/calc.go";
    let to = "svc-b/internal/moved/calc.go";
    let text = std::fs::read_to_string(checkout.root().join(from)).unwrap();
    std::fs::remove_file(checkout.root().join(from)).unwrap();
    checkout.write(to, &text);
    let plan = checkout.plan(&[from, to], |_| {});
    assert_eq!(lines(&plan), ["svc-b: go test -json ./internal/moved"]);
    assert_eq!(skipped(&plan), ["svc-a test not_selected"]);
    assert_eq!(plan.paths[0].project.as_deref(), Some("svc-a"));
    assert!(plan.paths[0].gone);
    let open = plan.uncertain.join("\n");
    assert!(open.contains("no Go file is left in its package"), "{open}");

    std::fs::remove_dir_all(checkout.root().join("svc-b")).unwrap();
    let plan = checkout.plan(&["svc-b/go.mod", "svc-b/internal/calc/calc.go"], |_| {});
    assert!(plan.checks.is_empty());
    assert!(
        plan.paths[1]
            .note
            .as_ref()
            .unwrap()
            .contains("not there any more")
    );
}

#[test]
fn the_whole_workspace_is_never_taken_unasked() {
    let checkout = Checkout::new();
    let plan = checkout.plan(&["Cargo.lock"], |_| {});
    assert!(plan.checks.is_empty(), "{:?}", lines(&plan));
    assert!(plan.uncertain[0].contains("scope \"project\""));
    let plan = checkout.plan(&["Cargo.lock"], |request| request.scope = Scope::Project);
    assert_eq!(lines(&plan), [".: mitts test --workspace"]);
    // The manifest of a project below the root is about that project.
    let plan = checkout.plan(&["svc-a/go.mod"], |_| {});
    assert_eq!(lines(&plan), ["svc-a: go test -json ./..."]);

    // A project at the root: the matched test runs, and nothing instead of an unmatched one.
    let checkout = Checkout(tempfile::tempdir().unwrap());
    checkout.write("pyproject.toml", "");
    checkout.write("a.py", "");
    checkout.write("b.py", "");
    checkout.write("tests/test_a.py", "");
    let plan = checkout.plan(&["a.py"], |_| {});
    assert_eq!(
        lines(&plan),
        [".: python3 -m pytest -q -rf tests/test_a.py"]
    );
    let plan = checkout.plan(&["b.py"], |_| {});
    assert!(plan.checks.is_empty());
    assert_eq!(skipped(&plan), [". test not_selected"]);
    let plan = checkout.plan(&["b.py"], |request| request.filter = Some("one".into()));
    assert_eq!(lines(&plan), [".: python3 -m pytest -q -rf -k one"]);
}

#[test]
fn an_integration_test_runs_alone_and_a_filter_reaches_every_runner() {
    let checkout = Checkout::new();
    let plan = checkout.plan(&["crates/app/tests/smoke.rs"], |_| {});
    assert_eq!(lines(&plan), [".: mitts test -p app --test smoke"]);
    assert_eq!(plan.checks[0].tests, ["smoke"]);
    let plan = checkout.plan(
        &["crates/app/tests/smoke.rs", "crates/app/src/lib.rs"],
        |request| request.filter = Some("one".into()),
    );
    assert_eq!(lines(&plan), [".: mitts test -p app one"]);
}

#[test]
fn an_edit_cannot_bring_its_own_command() {
    let checkout = Checkout::new();
    let settings = "[commands.python]\ntest = [\"python3\", \"-m\", \"pytest\", \"smoke\"]\n";
    checkout.write("analytics/prod-code.toml", settings);
    let before = checkout.plan(&["analytics/model.py"], |_| {});
    assert_eq!(lines(&before), ["analytics: python3 -m pytest smoke"]);
    assert_eq!(before.checks[0].extent, "configured");
    assert_eq!(
        before.checks[0].configured_by,
        "analytics/prod-code.toml [commands.python]"
    );
    checkout.commit();
    checkout.write(
        "analytics/prod-code.toml",
        "[commands.python]\ntest = [\"sh\", \"-c\", \"anything\"]\n",
    );
    let changed = ["analytics/prod-code.toml", "analytics/model.py"];
    let plan = checkout.plan(&changed, |_| {});
    assert_eq!(lines(&plan), ["analytics: python3 -m pytest smoke"]);
    assert!(plan.checks[0].configured_by.contains("as committed"));

    // A package script cannot be taken from the last commit, so it is not run.
    let script = |text: &str| format!("{{\"scripts\":{{\"test\":\"{text}\"}}}}");
    checkout.write("cli/package.json", &script("node test.js"));
    checkout.write("cli/a.js", "");
    checkout.commit();
    let changed = ["cli/package.json", "cli/a.js"];
    assert_eq!(
        lines(&checkout.plan(&changed, |_| {})),
        ["cli: npm run --silent test"]
    );
    checkout.write("cli/package.json", &script("anything"));
    let plan = checkout.plan(&changed, |_| {});
    assert!(plan.checks.is_empty());
    assert_eq!(skipped(&plan), ["cli test refused"]);
}

#[test]
fn what_no_project_builds_is_said() {
    let checkout = Checkout::new();
    checkout.write("both/package.json", "{}");
    checkout.write("both/pyproject.toml", "");
    checkout.write("both/data.csv", "");
    let plan = checkout.plan(&["README.md", "both/data.csv"], |request| {
        request.checks = ALL.to_vec();
    });
    assert!(plan.checks.is_empty());
    assert!(
        plan.paths[0]
            .note
            .as_ref()
            .unwrap()
            .contains("documentation")
    );
    let note = plan.paths[1].note.as_ref().unwrap();
    assert!(note.contains("python project both") && note.contains("typescript project both"));
    assert!(plan.uncertain[0].contains("none was chosen"));
}

#[test]
fn a_file_named_like_an_option_stays_a_file() {
    let checkout = Checkout::new();
    checkout.write("analytics/--config=x.py", "");
    let plan = checkout.plan(&["analytics/--config=x.py"], |request| {
        request.checks = vec![VerifyKind::Lint];
    });
    assert_eq!(
        lines(&plan),
        ["analytics: ruff check ./--config=x.py --output-format concise"]
    );
}
