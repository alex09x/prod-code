---
name: prod-code-search
description: Find code by behavior, symbol or exact text with prod-code.
---
Unknown file? Ask in English: `code_search {"query":"where do we retry connections","files":true,"limit":5}`.
No MCP? Use `prod-code search --files`. Inspect hits with `code_outline` and `code_definition`.
Known name? Use `code_symbols` or `code_references`. Exact text? Use `code_grep` or `prod-code grep`.
Avoid shell grep, rg and sed on source.
