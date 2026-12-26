# Symbol edits, handles and rollback in agent workflows

`code_workflow` previews take edits that name a declaration instead of quoting it.
The language server says where the declaration is, and the edit becomes a normal
part of the preview described in [guarded edits](agent-workflow-edits.md). It can
stand beside text edits, a patch and other files, and nothing is written before
`apply`.

```json
{
  "steps": [{
    "id": "proposal",
    "tool": "preview",
    "args": {
      "edits": [
        {"op": "add_field", "symbol": "Order", "text": "pub total: u64"},
        {"op": "replace_body", "symbol": "Order::price", "text": "self.total * 2"},
        {"op": "set_doc", "symbol": "Order::price", "text": "The price of both halves."},
        {"op": "add_import", "path": "src/order.rs", "import": "use std::fmt;"}
      ],
      "validate": true
    }
  }]
}
```

## Declarations

Each edit has `op`, `symbol`, an optional `path` that narrows the lookup, and
`text`. A name with several declarations is refused with the candidates.

| `op` | What changes |
| --- | --- |
| `replace_body` | The body of a function. The signature, comments, attributes and a Python docstring stay |
| `set_doc` | The documentation. Give the text without comment signs |
| `add_field` | A field after the last one |
| `add_method` | A method: in the class, in the type's own `impl` in Rust, after the type's methods in Go |
| `add_member` | Any text as the last member of the body |
| `replace` | The declaration. Comments, attributes and decorators above it stay |
| `delete` | The declaration with its comments, attributes and decorators |
| `insert_before`, `insert_after` | Text beside the declaration, on lines of its own |

`text` is indented for the place it goes to, so write it as if it started at the
left margin.

| Language | Fields | Methods | Documentation |
| --- | --- | --- | --- |
| Rust | struct, enum | own `impl` in the file, created if missing | `///` |
| Go | struct | after the type and its methods | `//`, above directives |
| Python | class variables | class | docstring |
| TypeScript, JavaScript | class, interface, enum | class | `/** */` |
| C++ | class, struct, enum | class, struct | `///` |
| C | struct, enum | no | `///` |
| Swift | class, struct | class, struct | `///` |
| Java | class | class | `/** */` |

Some edits are refused, and the message says what to use instead: a field of a
Java enum, a method of a generic Rust type without an `impl` in the file, a body
for an arrow function that is one expression, and deleting a declaration that shares
its line with other code.

## Imports

`{"op": "add_import", "path": "src/a.ts", "import": "import { b } from 'b';"}` puts
the statement below the imports of the file, or where the first one belongs. For Go
the path is enough, as in `"import": "os"`. `remove_import` takes the statement out,
and with `name` only that name of its list. An import that is already there or is
missing is refused.

## Refactorings

```json
{"op": "refactor", "tool": "code_rename",
 "args": {"symbol": "Order", "new_name": "Purchase"}}
```

`tool` is `code_rename`, `code_change_signature`, `code_move` or `code_safe_delete`,
with the arguments of that tool. It runs with its own checks, and its edit goes into
the preview instead of the checkout. What it warns about is in
`refactoring_warnings`. A refactoring that reaches another repository or writes in
several steps cannot be part of a preview. An edit that meets a refactored piece of
text is refused as an overlap.

## Reading and handles

`read` returns a piece of a file and a handle to it:

```json
{"id": "seen", "tool": "read", "args": {"path": "src/lib.rs",
  "range": {"start_line": 10, "end_line": 24}}}
```

`{"symbol": "Order::price"}` reads a declaration with its comments. A later call can
name the handle in place of the text:

```json
{"op": "replace", "handle": "src/lib.rs#10-24@6f1c0a9be2d4.51c07be2", "text": "..."}
```

`replace`, `delete`, `insert_before` and `insert_after` take a handle. It names the
content that was read, so it is refused as stale after any change of the file, and it
belongs to one checkout. One `read` returns at most 64 KiB.

## Checking callers

With `validate` the analyzers check the files of the proposal. `also_check` adds files
the proposal does not change, such as callers of a changed function. The compiler does
not run in this check.

## Checkpoints and rollback

`apply` saves what it replaces before the first write and returns `checkpoint`.
`checkpoints` lists the last ones of this checkout.

```json
{"apply": true, "steps": [
  {"id": "undo", "tool": "rollback", "args": {"checkpoint": "1a29d431948-6d55ece5"}}
]}
```

A rollback looks at each file as it is now:

| `state` | Meaning |
| --- | --- |
| `restored` | It was as `apply` left it, and is as before again |
| `merged` | It was edited since. Only the lines of the change set went back |
| `already` | It is as it was before the change set |
| `conflict` | Later edits are in the same place. `reason` says more |

One conflict stops the whole rollback before it writes. `files` names the files to take
back when the others should stay. A rollback has a checkpoint of its own, so it can be
taken back too.

A failed check takes nothing back by itself. A write that was cut short can be rolled
back as well, because the checkpoint is saved first.

The last 50 checkpoints of each checkout are kept beside the other state of prod-code
in the user's directory, readable by the user only. They are not sent to a build node.
Those of a deleted checkout go a month after the last one was saved.
