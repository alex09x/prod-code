# Guarded text edits in agent workflows (development contract)

This extends the investigation prototype in #1795. The first guarded-edit slice is included in v0.3.49.
Preview and apply remain operations of `code_workflow`, rather than additional
public MCP tools.

## Preview before deciding to write

```json
{
  "steps": [{
    "id": "proposal",
    "tool": "preview",
    "args": {"edits": [{
      "path": "src/lib.rs",
      "old": "pub fn answer() -> u32 { 1 }",
      "new": "pub fn answer() -> u32 { 2 }"
    }]}
  }]
}
```

Preview reads current text, requires an unambiguous old snippet, and returns a
diff plus prepared `files` containing relative paths, original SHA-256 values,
and the replacements. It does not write, compile or run tests.

### Edits a preview takes

An edit without `op` replaces `old` with `new`. The others name their `op`:

| `op` | Fields besides `path` |
| --- | --- |
| `replace` | `old`, `new` |
| `delete` | `old` |
| `insert_before`, `insert_after` | `anchor`, `text` |
| `prepend`, `append` | `text`, put on lines of its own |
| `replace_range` | `range`, `text` |
| `delete_range` | `range` |
| `create_file` | `text`; missing directories are created |
| `delete_file` | |
| `move_file` (or `rename_file`) | `to`; missing directories are created |

`range` is `{"start_line": 3, "end_line": 5}`, 1-based and inclusive, for whole
lines. With `start_character` and `end_character` (1-based UTF-16 columns) it
starts at the first and ends before the second.

```json
{
  "steps": [{
    "id": "proposal",
    "tool": "preview",
    "args": {"edits": [
      {"path": "src/lib.rs", "old": "mod old_name;", "new": "mod new_name;"},
      {"op": "append", "path": "src/lib.rs", "text": "pub mod extra;"},
      {"op": "move_file", "path": "src/old_name.rs", "to": "src/new_name.rs"},
      {"op": "create_file", "path": "src/extra.rs", "text": "pub fn extra() {}\n"}
    ]}
  }]
}
```

Edits can also name a declaration, an import, a piece of a file read earlier or a
refactoring. See [symbol edits, handles and rollback](agent-workflow-symbol-edits.md).

A file can have several edits. All anchors and ranges are looked up in the file
as it is on disk, so an edit does not see the text of another one and their
order does not matter, except that insertions at one place keep it. A moved
file is named by its old path in all its edits. An anchor that occurs more than
once, two edits that overlap, a second creation of a path and a destination
that exists are refused before anything is prepared.

`patch` takes a unified diff, on its own or together with `edits`. It can change,
create, delete and rename files. A hunk goes to the line it names, or to the only
other place where its old lines are. A deletion has to hold the whole current
text. Mode changes, copies, symlinks and binary patches are refused.

Bytes no edit covers stay as they are. Text put into a file whose lines all end
in CRLF gets CRLF, and a file without a final newline still has none after an
`append`. Edits need UTF-8 text; a binary file can only be moved. Paths through
symlinks, outside the checkout or inside `.git` are refused. A change set is
limited to 32 files, 128 edits and 64 KiB of text.

`changes` in the answer lists each path with its effect (`modify`, `create`,
`delete` or `move`) and line counts. With `"validate": true` the answer also has
`validation`: the diagnostics of `code_validate_edits` for all files of the
proposal together, in memory. It uses what is left of `timeout_ms`, which can be up
to 120000 for such a preview. When the analyzers do not answer in time, the preview
is returned with `accepted: null` and the reason. The analyzers still see deleted
and moved files at their old paths, and `still_visible` names those.

Errors that a file had before the edit do not count against it. Outside Rust, an
error is an old one when the same code gives the same message in the same function,
class or other named block, wherever the edit moved it. An error about a module that
is not installed is also an old one when the edit changed its import line. A second
copy of an old error is new, and so is an old message on a changed line.

Review the preview in one call if a decision depends on seeing its diff. An
explicit combined call can preview and apply an already-authorized change, but
the internal preview is not a human approval checkpoint.

## Explicit apply and verification

```json
{
  "apply": true,
  "timeout_ms": 120000,
  "outputs": ["proposal", "write", "check"],
  "steps": [
    {"id": "proposal", "tool": "preview", "args": {"edits": [{
      "path": "crates/demo/src/lib.rs",
      "old": "pub fn answer() -> u32 { 1 }",
      "new": "pub fn answer() -> u32 { 2 }"
    }]}},
    {"id": "write", "tool": "apply", "args": {
      "files": {"$ref": "proposal#/files"}
    }},
    {"id": "check", "tool": "verify", "args": {
      "kind": "check", "path": "crates/demo/src/lib.rs", "timeout_secs": 60
    }}
  ]
}
```

In this Cargo example, `crates/demo` is a declared workspace member package. To check a
change across several projects, see [verify_changed](agent-workflow-verify-changed.md).

`apply:true` only permits explicit apply or verification steps; it does not
schedule them. The whole plan's permission checks run before its first step.
This includes `rollback`. These steps cannot use iteration or continue after an error. Ordinary read
steps keep their existing bounded iteration/recovery behavior.

For a separate preview call, copy its prepared `files` into the later apply
request. References address earlier steps within the current call, not a global
or persistent token store.

Apply revalidates all paths and expected file bytes before writing, under the
existing prod-code writer gates, then uses the journaled workspace-edit backend.
A prepared file also names the path it needs free (`absent`), for a creation or a
move, and the SHA-256 of its result. If any file does not match, nothing is
written.
The preflight can refuse a stale preview before application starts. Each apply
batch is independent: earlier batches are not automatically undone if a later
operation or check fails. Its `checkpoint` takes the batch back with
[`rollback`](agent-workflow-symbol-edits.md#checkpoints-and-rollback).

The response retains per-step `effects` even when `outputs` hides that step's
value. Successful application reports an applied status, the effect on each file
and all touched paths, both sides of a move included. Refusal before application
reports zero writes. After a write that failed, every file is compared with its
bytes before and after the change: the status is `rolled_back` when all are as
before, otherwise `not_confirmed` with the state of each file (`unchanged`,
`written` or `unknown`). A cancelled wait does not claim that changes were rolled
back.

Fingerprints detect content already changed when checked. Writer gates serialize
cooperating requests within one MCP process. Other MCP/CLI processes and external
editors can still change a path after the check; these gates are not cross-process
locks or a filesystem compare-and-swap. No crash-safe multi-file transaction is
promised. See [backend feasibility](workflow-staging-feasibility.md).

## Requested checks only

Verification accepts `check`, `lint` or `test` with an explicit project/file
`path`. `test` additionally requires a non-empty narrow `filter`. A Rust file
selects its project/package; it does not turn Cargo into a single-file checker.
The operation uses the existing verifier and preserves its failures, including
a Rust test filter matching no tests.

The scope must exist below the selected workspace root. Root aliases, missing
paths and escapes are refused. Literal verification arguments and scopes are
checked before the first step, including before any earlier apply. Values from
references are validated after resolution and again before starting the check.

Workflow preflight shares the ordinary verifier's filesystem-only command
planner. Rust and Go scopes that still select `--workspace` or `./...` are
refused, including container directories and root-level files the existing
verifier cannot narrow. Choose a member package/subdirectory instead. This is
also a current limitation for custom package layouts that cannot be narrowed.
Root Cargo package sources under `src`, `tests`, `examples` and `benches` select
that package explicitly, including when the workspace has sibling members.
Test runners that ignore the requested filter are refused before any earlier
apply; a non-empty filter string alone is not evidence of a narrow test run.
The final command is checked again during execution under the ordinary verifier
gates, so changed configuration cannot bypass the earlier planning check.

No verification runs merely because a preview or apply succeeded. Choose checks
according to the repository's validation policy; the workflow does not authorize
per-save builds or broader testing. A `verify` step takes at most 120 seconds and a
command of `verify_changed` at most 600. `timeout_ms` can be up to 600000 for a plan
with one of them and up to 120000 for other plans that write.
Remote work may still be running after a cancelled wait; a timed-out response
must not be read as successful verification or proof of rollback.
