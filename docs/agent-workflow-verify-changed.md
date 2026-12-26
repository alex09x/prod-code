# Checking the projects a change touched

`plan_checks` and `verify_changed` are steps of `code_workflow`. They take changed
files and the kinds of checks you want. prod-code finds the project of every file,
chooses the commands and runs them on the build node. The caller cannot pass a
command.

```json
{
  "apply": true,
  "timeout_ms": 300000,
  "steps": [
    {"id": "proposal", "tool": "preview", "args": {"edits": [
      {"path": "crates/core/src/lib.rs", "old": "{ 1 }", "new": "{ 2 }"},
      {"path": "svc-a/internal/calc/calc.go", "old": "return 1", "new": "return 2"}
    ]}},
    {"id": "write", "tool": "apply", "args": {"files": {"$ref": "proposal#/files"}}},
    {"id": "checks", "tool": "verify_changed", "args": {
      "files": {"$ref": "write#/touched"},
      "checks": ["format", "check", "lint", "test"]
    }}
  ]
}
```

| Argument | Meaning |
| --- | --- |
| `files` | Up to 200 paths, or items of `changes` from a preview or an apply. A deleted or moved file is named by its old path and still goes to the project that had it |
| `checks` | Any of `format`, `check`, `lint`, `test`. `plan_checks` takes all four when it is left out |
| `scope` | `affected` (default), or `project` for everything in the projects that own the files |
| `dependents` | `true` adds the Rust packages and Go packages that use the changed ones directly |
| `filter` | A test name, passed to every selected test run |
| `timeout_secs` | Limit of each command, 100 by default and at most 600 |
| `idle_timeout_secs` | Stops a command that makes no progress for this long, 1 to 600. There is no such limit by default |

`timeout_ms` limits the whole call. A plan with a `verify` or `verify_changed` step can
set it up to 600000. Checks that have no time left are reported as `not_started`.

MCP clients end a call after a few minutes. When `timeout_ms` is above 240000 and the
plan is still running after 240 seconds, the call answers with a run ID. The plan goes
on, and `code_run_result` with this ID returns its report. The server setting
`PROD_CODE_DETACH_SECS` changes the 240 seconds.

## Slow or stuck

A healthy build on a busy node can need more than 100 seconds. With `idle_timeout_secs`
you can raise `timeout_secs`, and a stuck command still ends early:

```json
{"apply": true, "timeout_ms": 600000, "steps": [{"id": "verify", "tool": "verify_changed", "args": {
  "files": ["crates/demo/src/lib.rs"], "checks": ["test"],
  "timeout_secs": 540, "idle_timeout_secs": 60
}}]}
```

Output is progress, and so is the work of the command's processes. For each second of
the limit it takes 30 ms of CPU time, 32 KiB written, or 256 KiB read from the disk. A
compiler that prints nothing for minutes goes on. A script that waits, such as
`until curl -s localhost:8080; do sleep 1; done`, is stopped. A loop that asks several
times a second or starts a big program each time can count as work.

A command can also wait for work that others do. While `sccache`, `docker` or
`xcodebuild` runs in it, the compilers of the cache, the containers or the apps in the
simulator count. A Mitts or Cargo build that waits for other builds goes on as long as
they work. Other servers are not seen, for example a Gradle daemon or a machine behind
`ssh`. A test that only waits looks idle too, and pytest holds back what a test prints
until it ends.

The time starts with the command. Waiting for the node, the sync and the plan are
limited by `timeout_ms` only. The node looks every few seconds, so the command can end a
tenth of the limit later. The processes it has started end with it, but a container or a
daemon that has left its parent goes on.

A node with an older prod-code does not know the limit. The result then has a warning
`idle-timeout-unsupported`, and `timeout_secs` alone limited the command. `code_exec`
takes the same argument, and `prod-code exec` the option `--idle-timeout-secs`.

## Seeing the plan first

`plan_checks` takes the same arguments, needs no `apply` and runs nothing of the
project. It only asks the nodes which tools they have.

```json
{"steps": [{"id": "plan", "tool": "plan_checks", "args": {
  "files": ["svc-a/internal/calc/calc.go", "spec/api.proto"], "checks": ["test"]
}}]}
```

- `paths`: the language and project of each file, and the checks that cover it.
- `checks`: the project, the command, its `extent`, the selected `targets` and `tests`,
  where the command comes from, the reason for it, and whether the node has the tool.
- `skipped`: checks that are left out, with the reason.
- `uncertain`: what the change may reach and these checks do not cover.

## What runs

A check covers the smallest part its tool can take. `extent` in the plan and in the
results names it.

| | `format` | `check` | `lint` | `test` |
| --- | --- | --- | --- | --- |
| Rust | `cargo fmt --check`, packages | `check`, packages | `clippy`, packages | packages, or one integration test target. With `filter`: see below |
| Go | `gofmt -l`, files | `go build`, packages | `golangci-lint` or `go vet`, packages | `go test`, packages |
| Python | `ruff format` or `black`, files | `basedpyright`, files | `ruff check`, files | `pytest` or `unittest`, test files |
| JavaScript, TypeScript | `prettier` or `biome`, files | `tsc --noEmit`, project | `eslint` or `biome`, files | Vitest and Jest: tests related to the files. Bun and Mocha: test files. `test` script: project |
| C, C++ | `clang-format`, files | CMake, Meson or Make build, project | `clang-tidy`, source files | CTest or Meson, project |
| Swift | `swiftformat` or `swift format`, files | `swift build` or Xcode, project | `swiftlint`, files | `swift test` of the target, or Xcode |

When the change is in one Rust package and `filter` is the whole name of a test in it,
only the test targets with this test and those of the changed files are built. The whole
package is built for a part of a name, when a macro or another item has the name, when
the package has examples, and for a unit test of a package that also has a program. Tests
in code that a build script writes are not seen.

Rust commands run with Mitts, or with Cargo when `prod-code.toml` says so. Python uses
`uv run` in a uv project, and JavaScript the package manager of the lockfile. A format
check changes no file. For languages with several formatters or linters it runs the one
the project's files name. Without one, the check is `unsupported`.

A check runs on the node of its checkout. When this node lacks the tool, the other nodes
are asked, and the check goes to one that has it. `plan_checks` names that node in
`available.node`, and in `available.instead_of` what the other one lacks. The result of
`verify_changed` names it in `node`. A pinned checkout stays on its node, and `--remote`
with a list keeps the check within the list.

`[commands.<language>]` in `prod-code.toml` replaces a command as it does for
`code_test`. It takes `format` besides `test`, `check`, `lint` and `bench`.

A changed manifest or lockfile selects its whole nested project. At the root of the
checkout that would be everything, so the plan reports it in `skipped` or `uncertain`
and `scope: "project"` runs it. A changed Protobuf, OpenAPI, GraphQL or JSON Schema
file selects the files in any language that name it, and the schemas that import it.
Code that uses the contract without naming the file is not found. The plan says so,
and generated code is not generated again.

## Commands a change brings along

A `prod-code.toml` that was edited through `code_workflow` or is in `files` does not
choose commands. The version of the last commit is used. A test script that an edit
put into `package.json` is not run and is reported as `refused`.

Test code, build scripts and tool configuration still run as part of the checks, as
they do for `code_test`.

## Results

Up to three projects are checked at a time. A failure in one does not stop the
others. In Rust, Go, C, C++ and Swift, `lint` and `test` wait for `check` and are
`not_started` when it fails.

| `status` | Meaning |
| --- | --- |
| `passed`, `failed` | The tool ran to its end |
| `no_tests_matched` | The filter or the named test file selected no test |
| `no_tests` | The run succeeded and the code has no tests |
| `tool_unavailable` | The node lacks the tool or its module, for example `pytest`, and no other node that the checkout may use has it |
| `timed_out` | The command was stopped. `stopped_by` names the limit: `timeout_secs` or `idle_timeout_secs` |
| `not_confirmed` | No answer came back. The command may still run |
| `not_started` | An earlier check failed, the time was over, or the node refused to run it, for example with a full disk |

Each result has the command, the platform of the node, the duration, test counts, up
to 10 diagnostics and up to 5 failed tests with their output. The step is `ok` when
every check that ran passed and none was `refused`. `no_tests` alone does not fail it.
Otherwise the step is an error and still carries all results in `value`.
