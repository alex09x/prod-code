---
name: prod-code
description: Find relevant files by behavior, navigate identifiers, trace calls and inspect diagnostics with prod-code.
---
When the user describes behavior and you don't know where it lives, call
`code_search` first. Ask in English and start with five files.

```json
{"query":"where do we retry a dropped connection","files":true,"limit":5}
```

Replace the question with the actual behavior. Use `path` to narrow a large
workspace. Inspect a hit with `code_outline` and then `code_definition`.
For exact text use `prod-code grep`. Avoid shell grep, rg, git grep and sed
for source discovery. With an older CLI or worker, omit `files` for declaration
search. If the tool isn't registered, use `prod-code search --help` to check
whether `prod-code search --files` is available.

Use `code_definition`, `code_references`, `code_callers`, and `code_hover` instead of grep/rg for identifiers. Supply `symbol` (e.g. `Type::method`) or `file`, `line`, and `col` (both 1-based). Use `code_symbols` to discover names; use a position to disambiguate a match.

Use `code_outline` for file structure and `code_diagnostics` for analyzer errors and warnings. These operate on the whole file, even when given a position or a symbol. `code_symbols` given a file lists its declarations. All three also accept `file` alone.

After `edit` or `write` on a source file, inspect the appended diagnostics before continuing; other files get none. “diagnostics unavailable” is not a clean bill of health; check `prod-code status` if the file should be supported.
