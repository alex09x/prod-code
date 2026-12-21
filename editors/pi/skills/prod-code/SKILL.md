---
name: prod-code
description: Find source files by behavior and navigate code with prod-code.
---
Unknown file? Ask in English: `code_search {"query":"where do we retry connections","files":true,"limit":5}`.
Inspect hits with `code_outline`, then `code_definition`. Known name? Use `code_symbols` or `code_references`.
Exact text? Use `prod-code grep`. Avoid shell grep, rg and sed on source.
Omit `files` for declarations or older workers.
