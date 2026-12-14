# prod-code for Zed

The language servers run on your build nodes, and Zed talks to them through `prod-code lsp`.
For each language that is the language's own server, started for your editor session in the
node's copy of the checkout:

| Zed server | on the node | language |
|---|---|---|
| `prod-code-rust` | Rust Intelligence (`ridx lsp`) | Rust |
| `prod-code-go` | gopls | Go |
| `prod-code-cpp` | clangd | C, C++ |
| `prod-code-python` | basedpyright | Python |
| `prod-code-typescript` | the TypeScript server | TypeScript, TSX, JavaScript |
| `prod-code-swift` | sourcekit-lsp (a macOS node) | Swift |

Everything the server speaks reaches Zed, in both directions:

- completion, diagnostics, code actions and inlay hints;
- the diagnostics and extensions advertised by the selected language server;
- the settings you give the server.

A save reaches the node before the server hears of it, so the check sees what you saved.
Definitions in the standard library, a dependency or a generated file are copied from the node
into a read-only mirror, `~/Library/Caches/prod-code/remote/<node>/`, and open from there.

## Install

1. Follow the [two-machine guide](../../README.md#install). Install the client on the
   machine running Zed. Make sure Zed inherits the client’s PATH and
   `PROD_CODE_REMOTE`. Run `prod-code status` in the checkout to check connectivity.
2. In Zed, run `zed: install dev extension` and choose this directory (`editors/zed`). Zed
   builds it with the Rust toolchain installed through rustup.
3. Choose the servers per language in `settings.json`:

```json
{
  "languages": {
    "Rust": { "language_servers": ["prod-code-rust", "!rust-analyzer", "..."] },
    "Go": { "language_servers": ["prod-code-go", "!gopls", "..."] },
    "C++": { "language_servers": ["prod-code-cpp", "!clangd", "..."] },
    "Python": { "language_servers": ["prod-code-python", "!basedpyright", "!pyright", "..."] },
    "TypeScript": { "language_servers": ["prod-code-typescript", "!vtsls", "!typescript-language-server", "..."] }
  }
}
```

A `.zed/settings.json` in a project does the same for that project only.

## Rust

Install the matching `ridx` and `ridx-driver` binaries on the node. Select
`prod-code-rust` in Zed. The exclusion in the example above prevents a second
Rust server from running locally. See the [Rust toolchain guide](../../docs/build-node-toolchains.md).


## Settings

- `lsp.<server>.binary.path`, `.arguments`, `.env`: how the extension starts the server. The
  default is `prod-code lsp --language <language>`, found on the worktree's `PATH`.
- `lsp.<server>.initialization_options` and `.settings` go to the server. When a prod-code server
  has none of its own, it uses the corresponding server settings: `lsp.ridx.*`,
  `lsp.gopls.*`, `lsp.clangd.*`, `lsp.basedpyright.*`, `lsp.vtsls.*`, `lsp.sourcekit-lsp.*`.

## When something is off

- **macOS: the server fails to start with "No route to host (os error 65)".** A process an
  app starts reaches the local network only when that app is allowed to, and Zed has not
  needed it before. Turn Zed on under System Settings > Privacy & Security > Local Network,
  then restart the language server (`editor: restart language server`). The same message
  shows in Zed's notification, since `prod-code lsp` answers `initialize` with the reason when
  it cannot start.

- `PROD_CODE_LSP_TRACE=/tmp/lsp.log`, in `lsp.<server>.binary.env`, logs every message the
  bridge carries, with its method, id, size and time.
- `zed: open language server logs` shows the server's own log.
- Report a bug in prod-code with `prod-code report-issue`.
