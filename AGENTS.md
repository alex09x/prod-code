# Working on prod-code

These rules apply to every agent session in this repository. `CONTRIBUTING.md` is the
full version; this is the part that is not optional.

## Process

- Work is tracked on GitHub. Before writing code: find or open the issue, with the exact
  command that reproduces the problem and its current output. After: open a pull request
  from a branch, filled in with the template (Problem, Change, Reproduce and verify,
  Measurements, Checks, `Closes #N`). No direct commits or pushes to `main`.
- Label every issue and PR when you open it: one type (`bug`, `enhancement`,
  `documentation`, `perf`; `test` or `release` for PRs that are only that) and the areas it
  touches (`gateway`, `client`, `mcp`, `cluster`, `worktree`, `infra`, `test`). A PR takes
  the labels of the issue it closes. `report-issue --label X` / `code_report_issue {labels}`.
- Hosted CI checks completed PRs; see `docs/github-actions.md`. Follow the Development validation policy: during the edit
  loop, run only new or directly affected tests. Immediately before committing, run
  formatting and lint checks once on the completed change (`cargo fmt --all -- --check`,
  `code_lint`), followed by ONE final compile/test gate for the changed deliverable
  (`code_test` / `code_check`) on a build node, never on the developer's machine, and paste
  what they printed into the PR. Do not run standalone builds, formatters, or workspace-wide
  lint in the edit loop.
- Every PR shows how to repeat the result: commands, output before, output after, node
  kind. Performance and correctness claims come with before/after numbers.
- Merge only with recorded checks; squash-merge, delete the branch.
- If a prod-code tool fails because prod-code is at fault, you must file it with
  `code_report_issue` before you finish the task. A workaround does not end the work; the
  fault still gets its own issue.

## Use prod-code on prod-code

This repository is worked on with the tool it builds, and only with it. That is how the tool
gets tested on real work, and how its bugs are found before a user finds them.

- **Start with ranked files when you don't know where behavior lives.** Ask
  `code_search` with `{"query":"where do we retry a dropped connection","files":true,"limit":5}`
  or run `prod-code search --files --limit 5 "where do we retry a dropped connection"`.
  Replace the example with an English description of the task. Follow a hit with
  `code_outline` and `code_definition`. For a known symbol go directly to the AST
  tools. For an exact string or regex use `code_grep`. Do not explore source with
  shell `grep`, `rg`, `git grep` or `sed`. If the client or worker lacks file
  search, use declaration search without `files` and narrow with the AST tools.

- **Navigate** with `code_definition`, `code_references`, `code_callers`, `code_callees`,
  `code_outline`, `code_symbols`, `code_hover`, and `code_grep` (or `prod-code def|refs|callers|
  outline|symbols|hover|grep`). Use AST tools for code structure and identifiers; use `code_grep` (`prod-code grep`) for literal strings, error messages, regexes, or symbol prefixes.
- **Targeted reading policy**: Never read entire files (`view_file` without line boundaries, or `cat`) merely to plan or execute a local change. Use `code_definition(symbol)` to inspect symbols (defaults to `body: true`), `code_outline` or `code_symbols` to locate line ranges, or specify a narrow slice (`StartLine`/`EndLine`, typically 30–60 lines) around the edit.
- **Change code** with the refactoring tools where one fits: `code_rename`, `code_move`,
  `code_change_signature`, `code_extract_parameter`, `code_extract_field`,
  `code_encapsulate_field`, `code_introduce_parameter_object`, `code_assist`. Optional
  lightweight `code_validate_edits` checks the completed coherent batch, not each file/save,
  and must not launch a build/test. No scripted text surgery (sed, python) on source files.
- **Build, test and lint** with `code_check`, `code_test`, `code_lint` and `code_exec`, which
  run on a build node. During development, run only new or directly affected tests; read
  existing failure logs first (`code_diagnose_failure` executes tests and is not passive analysis).
- **When the tool is wrong, slow, confusing or missing something**, that is an issue. Open it
  with the command that shows the problem and its output, then fix it like any other change.
  A workaround is not the fix.

## Source file attribution headers

When creating a new first-party source file or making a substantive requested edit to an existing source file, ensure it carries the project's standard attribution header:

```rust
/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
```

Preserve existing accurate headers. Do not perform repository-wide header sweeps or touch otherwise unrelated files.

## Compact source files

Keep source files compact, focused, and single-purpose:
- **Target size**: 100–300 lines (sweet spot).
- **Upper threshold**: 400 lines. When a source file exceeds 400 lines, decompose it into cohesive submodules (e.g. separate data types/models, helpers, sub-command dispatchers).
- **Exceptions**: Generated code, large lookup tables / static constant matrices, compiler/grammar specs, and test fixtures where splitting causes artificial fragmentation.

## Privacy

This repository is public. Never write private IP addresses, host names, home
directory paths, credentials, or the names of internal tools and knowledge bases into
code comments, commits, issues or pull requests. Describe nodes as "a Linux build
node", "a macOS node", "the developer workstation".

## Authorship

Commits and PRs carry no generated co-authorship trailers or "generated with" lines.
