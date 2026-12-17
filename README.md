<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/ignite-dark.svg">
    <img src="assets/ignite-light.svg" width="308" alt="prod-code">
  </picture>
</p>
<h1 align="center">Code&nbsp;here. Build&nbsp;there.</h1>
[![Indexed on TensorBlock MCP Index](https://mcp-index.tensorblock.co/v1/servers/github-alex09x-prod-code-4848bdd7/badge.svg)](https://www.tensorblock.co/mcp/servers/github-alex09x-prod-code-4848bdd7)

<p align="center">Keep your editor and Git checkout on the laptop. A second machine indexes the code and runs your builds and tests.</p>
<p align="center"><a href="#install"><strong>Quick start</strong></a> · <a href="https://prod.codes/prod-code/demo.mp4?v=ignite-mix2">▶ Watch demo</a> · <a href="https://prod.codes/prod-code/">prod.codes</a> · <a href="REFERENCE.md">Reference</a></p>

[![Watch demo — prod-code](assets/demo.webp)](https://prod.codes/prod-code/demo.mp4?v=ignite-mix2)

**English** · [Русский](https://github.com/alex09x/prod-code/blob/main/readme/README.ru.md) · [简体中文](https://github.com/alex09x/prod-code/blob/main/readme/README.zh-CN.md) · [Español](https://github.com/alex09x/prod-code/blob/main/readme/README.es.md) · [Português (Brasil)](https://github.com/alex09x/prod-code/blob/main/readme/README.pt-BR.md) · [日本語](https://github.com/alex09x/prod-code/blob/main/readme/README.ja.md) · [Deutsch](https://github.com/alex09x/prod-code/blob/main/readme/README.de.md) · [Français](https://github.com/alex09x/prod-code/blob/main/readme/README.fr.md) · [한국어](https://github.com/alex09x/prod-code/blob/main/readme/README.ko.md) · [العربية](https://github.com/alex09x/prod-code/blob/main/readme/README.ar.md)

## What comes back to your editor

**LSP / MCP / CLI** → `prod-code` → `prod-code-server` → `gopls` · `ridx` · `go` · `cargo`

| prod-code | CLI |
|---|---|
| Find a definition → `double.go:2:6` | `prod-code def --symbol Double` |
| Run one test → `got 5` → `PASS` | `prod-code test TestDouble` |
| Build the package | `prod-code exec -- go build ./...` |

<a id="install"></a>
## Install

### Let an agent install it

Copy this block into an agent with terminal access. It will ask which machines to use. You can paste it as is.

```text
Install prod-code on this computer and the build hosts I choose.
Follow https://github.com/alex09x/prod-code/blob/main/docs/agent-setup.md
Ask for my SSH aliases, language, editor and whether I want a trial
or a persistent setup. Show the plan and ask before making changes.
Use existing SSH trust and matching verified releases. Keep gateways
private. Never request secrets in chat or overwrite unrelated settings.
Test each host with a disposable project before using my repositories.
Report the executor, definition and test results, failures and rollback.
```

[Agent guide](docs/agent-setup.md) · [Plain text](scripts/packaging/setup-prompt.txt)

### Try one host over SSH

Install both commands with `brew install alex09x/apps/prod-code`. This leaves services stopped. Replace `build-box` with a trusted SSH alias. For Go, the host needs Go and gopls. Run this on your laptop and keep the terminal open.

`prod-code setup --ssh build-box --language go`

[Add more hosts or start at login](docs/workers.md)

### Set up two machines manually

[Manual installation](docs/distribution.md#check-a-download-by-hand) · [SHA256SUMS](https://github.com/alex09x/prod-code/releases/latest/download/SHA256SUMS)

Both roles have [native downloads](https://github.com/alex09x/prod-code/releases/latest) for GNU/Linux x86-64 and ARM64 (glibc 2.35+) and macOS on Apple Silicon. Install Go 1.22+ and a compatible `gopls` on the build machine for this example. The laptop needs Git.

Use two trusted machines. Clients can copy source and run commands as the gateway user. In a separate laptop terminal, replace `build-box` with your SSH host, run the command below and leave it open.

`ssh -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:19400:127.0.0.1:9400 build-box`

On each machine, download and inspect the script before running it. It checks the release SHA-256 and installs in `~/.local/bin`.

```sh
curl -fsSLo install.sh https://prod.codes/install.sh
export PATH="$HOME/.local/bin:$PATH"
```

### Build machine · leave the gateway running

```sh
sh install.sh server
prod-code-server --bind 127.0.0.1:9400 --storage "$HOME/prod-code-workspaces"
```

### Laptop · keep this shell open

```sh
sh install.sh client
export PROD_CODE_REMOTE=127.0.0.1:19400
export PROD_CODE_PIN_NODE=remote
prod-code status
```

## Run one test from the laptop

```sh
mkdir pc-demo && cd pc-demo
git init -q
printf 'module example.org/demo\n\ngo 1.22\n' > go.mod
printf 'package demo\nfunc Double(n int) int { return n + 2 }\n' > double.go
cat > double_test.go <<'GO'
package demo
import "testing"
func TestDouble(t *testing.T) {
    if got := Double(3); got != 6 { t.Fatalf("got %d", got) }
}
GO
prod-code test TestDouble
```

Expect `got 5`. Open this folder in your editor, use `prod-code lsp --language go` as its Go language server with the same environment and jump from `Double(3)` to its definition. The CLI equivalent is

```sh
prod-code def --symbol Double
```

In `double.go`, change `n + 2` to `n * 2`, save and run the same test again. Expect a pass.

```sh
prod-code test TestDouble
```

## One run of this example

Client and gateway on one Linux ARM64 machine over loopback. Elapsed time per command, including startup. Network latency between machines is excluded.

| Failed test | Definition | Passing test |
|---:|---:|---:|
| 1.30 s | 0.66 s | 0.65 s |

Go 1.27.1 · gopls 0.23.0 · [Reproduce](scripts/ci/native_smoke.py) · `python3 scripts/ci/native_smoke.py v0.3.76 --demo`

## Editors and agents

For MCP, launch `prod-code mcp` over stdio in the checkout with `PROD_CODE_REMOTE` set. Call `code_definition` with `{"symbol":"Double"}`. The gateway needs the tools for each language. See the reference for Rust, Go, C/C++, Python, TypeScript and Swift, configuration, measurements and limitations.

[docs/distribution.md](docs/distribution.md) · [REFERENCE.md](REFERENCE.md) · [editors/zed/README.md](editors/zed/README.md) · [editors/pi](editors/pi) · [CONTRIBUTING.md](CONTRIBUTING.md)

## Citation

For all archived versions, use [DOI 10.5281/zenodo.23028284](https://doi.org/10.5281/zenodo.23028284). For v0.4.2, see [CITATION.cff](CITATION.cff) or copy the BibTeX entry below.

```bibtex
@software{panasenko_2026_25305077,
  author       = {Panasenko, Alexander},
  title        = {prod-code — Remote Code Intelligence for Fleets of Coding Agents},
  month        = dec,
  year         = 2026,
  publisher    = {Zenodo},
  version      = {0.4.2},
  doi          = {10.5281/zenodo.25305077},
  url          = {https://doi.org/10.5281/zenodo.25305077},
}
```

## License

You can use prod-code under either [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE).
