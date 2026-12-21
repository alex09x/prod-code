# Find files on a worker

Use file search when a question could lead to a test, configuration file, or guide. The default search still returns individual declarations.

```sh
prod-code search --files "multicast listener" --path docs --limit 3
```

This repository has a matching line in [docs/workers.md](workers.md). Each result shows a path relative to the workspace, a representative line, ranking signals and a short excerpt. A match based on a path or a related identifier may point to the first nonblank line. Use `prod-code grep` for exact occurrences.

The same request through MCP uses `code_search` with these arguments.

```json
{"query":"multicast listener","files":true,"path":"docs","limit":3}
```

Upgrade the selected worker along with the client. An older worker can ignore a new request field. The client checks the reply for file-search support before displaying any matches.

## How agents choose a tool

If you know the behavior but have no starting file, ask an English question with
`code_search`, set `files` to `true` and start with five results. Inspect a
source hit with `code_outline` and open the relevant declaration with
`code_definition`. Skip discovery for a known symbol. For an exact error
message or regex, use `code_grep`.

Check `tools/list` for the `files` property or `prod-code search --help` for
`--files`. If either end lacks support, omit the flag to search declarations.
MCP instructions guide the agent. The optional shell hooks can also deny
direct source searches and point the agent to the appropriate tool.

## Include context

The query can be an English question or a JSON object encoded as a string. Use paths relative to the workspace and include only context you want to send to the worker.

```sh
prod-code search --files '{"intent":"Which tests cover worker placement?","anchor_file":"crates/prod-code-mcp/src/cluster/mod.rs"}'
prod-code search --files '{"failure_excerpt":"error: connection refused","command":"cargo test"}'
```

- `intent`, `pr_title` and `pr_body` describe the change.
- `anchor_file` and `anchor_diff` supply a starting file and its patch. `changed_file` or `implementation_files` can supply other starting paths. The latter accepts up to 32 files.
- `changed_file_summary` can describe changes to existing test files.
- `failure_excerpt` and `command` carry a failure and its invocation.
- `given_file`, `review_comment` and `diff_hunk_context` provide review context. The supplied file remains eligible.

Context paths only look up documents in the index. They never request a read from the worker filesystem.

## Where the work runs

1. The CLI or MCP client uses normal placement, confirms the pin, and syncs the checkout. A language server is unnecessary for this request.
2. The selected gateway reads its synchronized copy. Tantivy searches paths, content and names. Tree-sitter extracts names and identifier mentions. The worker also indexes compound identifiers and their parts.
3. The worker combines ranked lists using reciprocal rank fusion. An identifier shared between files is a clue to a relationship. It does not prove a call or dependency.
4. For a failure or change with an anchor, a second pass can reorder the first 100 files. For changes it keeps the first five in place. Ordinary questions and review requests skip this pass.
5. The worker returns one hit per file. The client renders the results without building another index. File search needs neither embeddings nor a GPU.

The worker builds the index on demand. It caches up to two workspace entries with one active path scope per workspace. A scope change builds a new snapshot. After a sync update, the next query checks membership, reuses unchanged text and syntax data, and rebuilds the combined search structures. Workspace eviction discards the entry. The first query after a change can cost more than a warm query.

## Coverage and limits

Only synchronized files can appear. Git-tracked documentation can be present even when the non-Git sync policy omits documentation. Unsaved editor buffers are outside this search. Symlinks, hidden directories other than `.config`, common build directories, binary files, invalid UTF-8 and files over 2 MiB are skipped. Narrow the path for large trees. The worker limits a scope to 25,000 entries and 64 MiB of text. A query can contain up to 64 KiB. The default result limit is 10 and the maximum is 500.

Rust, Go, Swift, Python, Java, JavaScript including JSX, TypeScript, TSX, C and C++ have built-in parsers. Files over 200,000 bytes use text and path search. Parser coverage varies by language. A syntax tree does not provide type resolution.

## Optional grammars

The gateway never fetches parser libraries at query time. An operator can set `PROD_CODE_SEARCH_GRAMMARS` on the server to an absolute path containing trusted native parsers for the worker OS and architecture. Use the [language pack 2.2.0 release](https://github.com/xberg-io/tree-sitter-language-pack/releases/tag/v2.2.0) and verify the archive against its published checksums. Keep that directory outside synced projects and writable only by the administrator.

The worker passes eligible text to a short-lived helper process. A missing parser or a failed parse leaves text and path matches available. If the helper stalls, the worker terminates it after a one-second response timeout and skips further external parsing for that refresh. The helper runs under the gateway account. Process isolation limits the effect of crashes and hangs, but it does not sandbox untrusted native code.
